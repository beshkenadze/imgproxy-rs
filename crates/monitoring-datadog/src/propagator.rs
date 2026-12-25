use std::borrow::Cow;
use std::collections::BTreeMap;

use http::{HeaderMap, HeaderName, HeaderValue};
use percent_encoding::percent_decode_str;

use crate::log::warn;
use crate::otel_state::{OtelState, is_lower_hex};
use crate::sampler::PRIORITY_AUTO_KEEP;
use crate::trace::{DECISION_MAKER, SamplerName, TRACE_ID_128, TRACESTATE, Trace, TraceId};

const TRACE_ID: &str = "x-datadog-trace-id";
const PARENT_ID: &str = "x-datadog-parent-id";
const PRIORITY: &str = "x-datadog-sampling-priority";
const ORIGIN: &str = "x-datadog-origin";
const TAGS: &str = "x-datadog-tags";
const BAGGAGE_PREFIX: &str = "ot-baggage-";

const B3_TRACE_ID: &str = "x-b3-traceid";
const B3_SPAN_ID: &str = "x-b3-spanid";
const B3_SAMPLED: &str = "x-b3-sampled";
const B3_SINGLE: &str = "b3";

const TRACEPARENT: &str = "traceparent";
const BAGGAGE: &str = "baggage";

const DD_MEMBER_MAX_SIZE: usize = 256;
const MEMBER_MAX_SIZE: usize = 512;
const TRACESTATE_MAX_SIZE: usize = 4096;
const TRACESTATE_MAX_MEMBERS: usize = 32;

const BAGGAGE_MAX_ITEMS: usize = 64;
const BAGGAGE_MAX_BYTES: usize = 8192;

/// The trace tag with the reason why the propagating tags were lost.
const PROPAGATION_ERROR: &str = "_dd.propagation_error";
/// The propagating tags that are in the tracestate have this prefix.
const PROPAGATING_PREFIX: &str = "_dd.p.";

pub(crate) type Baggage = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Style {
    Datadog,
    TraceContext,
    Baggage,
    B3Multi,
    B3Single,
}

const DEFAULT_STYLES: [Style; 3] = [Style::Datadog, Style::TraceContext, Style::Baggage];

fn parse_styles(names: &str) -> Vec<Style> {
    let names = names.to_lowercase();
    if names == "none" {
        return Vec::new();
    }

    let mut styles = Vec::new();
    // Go checks an empty value after the generic variables.
    for name in names.split(',').filter(|_| !names.is_empty()) {
        styles.push(match name {
            "datadog" => Style::Datadog,
            "tracecontext" => Style::TraceContext,
            "baggage" => Style::Baggage,
            "b3" | "b3multi" => Style::B3Multi,
            "b3 single header" => Style::B3Single,
            "none" => {
                warn(
                    "Propagator \"none\" has no effect when combined with other propagators. \
                     To disable the propagator, set to `none`",
                );
                continue;
            }
            name => {
                warn(format_args!("unrecognized propagator: {name}"));
                continue;
            }
        });
    }
    if styles.is_empty() {
        styles.extend(DEFAULT_STYLES);
    }
    styles
}

/// What to do with the trace of an incoming request.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Behavior {
    Continue,
    Restart,
    Ignore,
}

pub(crate) struct Propagator {
    inject: Vec<Style>,
    extract: Vec<Style>,
    extract_first: bool,
    behavior: Behavior,
    max_tags_len: usize,
}

/// The trace of an incoming request.
#[derive(Default)]
pub(crate) struct Remote {
    pub(crate) trace_id: TraceId,
    pub(crate) span_id: u64,
    pub(crate) origin: String,
    /// The last Datadog span before this service, if `span_id` is of another
    /// tracer.
    pub(crate) reparent_id: String,
    pub(crate) baggage: Baggage,
    pub(crate) trace: Trace,
    /// Whether only the baggage is known.
    pub(crate) baggage_only: bool,
}

/// The span that the headers describe.
pub(crate) struct Local<'a> {
    pub(crate) trace_id: TraceId,
    pub(crate) span_id: u64,
    pub(crate) origin: &'a str,
    pub(crate) baggage: &'a Baggage,
}

enum ExtractError {
    NotFound,
    Corrupted,
}
use ExtractError::{Corrupted, NotFound};

type Extracted = Result<Remote, ExtractError>;

impl Propagator {
    pub(crate) fn new(
        inject: &str,
        extract: &str,
        extract_first: bool,
        behavior: &str,
        max_tags_len: usize,
    ) -> Self {
        Self {
            inject: parse_styles(inject),
            extract: parse_styles(extract),
            extract_first,
            behavior: match behavior {
                "continue" | "" => Behavior::Continue,
                "restart" => Behavior::Restart,
                "ignore" => Behavior::Ignore,
                _ => {
                    warn(format_args!(
                        "unrecognized propagation behavior: {behavior}. Defaulting to continue"
                    ));
                    Behavior::Continue
                }
            },
            max_tags_len,
        }
    }

    /// Go also makes span links, but it drops them when the span starts.
    pub(crate) fn extract(&self, headers: &HeaderMap) -> Option<Remote> {
        if self.behavior == Behavior::Ignore {
            return None;
        }

        let baggage = if self.extract.contains(&Style::Baggage) {
            extract_baggage(headers)
        } else {
            Baggage::new()
        };

        let mut found: Option<Remote> = None;
        for style in &self.extract {
            match (&mut found, self.extract_one(*style, headers)) {
                (None, Ok(remote)) => {
                    found = Some(remote);
                    if self.extract_first {
                        break;
                    }
                }
                // A broken trace of the first style hides the other ones.
                (None, Err(Corrupted)) => return None,
                (Some(remote), Ok(w3c))
                    if *style == Style::TraceContext && remote.trace_id == w3c.trace_id =>
                {
                    self.merge_trace_context(remote, w3c, headers);
                }
                _ => {}
            }
        }

        let mut remote = match found {
            Some(remote) => remote,
            None if baggage.is_empty() => return None,
            None => Remote {
                baggage_only: true,
                ..Remote::default()
            },
        };
        remote.baggage.extend(baggage);

        if self.behavior == Behavior::Restart {
            return Some(Remote {
                baggage: remote.baggage,
                baggage_only: true,
                ..Remote::default()
            });
        }

        remote.trace.locked = remote.trace.priority().is_some();
        Some(remote)
    }

    fn extract_one(&self, style: Style, headers: &HeaderMap) -> Extracted {
        match style {
            Style::Datadog => self.extract_datadog(headers),
            Style::TraceContext => extract_trace_context(headers),
            Style::B3Multi => extract_b3_multi(headers),
            Style::B3Single => extract_b3_single(headers),
            Style::Baggage => Err(NotFound),
        }
    }

    /// Adds what the W3C headers know about the same trace.
    fn merge_trace_context(&self, remote: &mut Remote, w3c: Remote, headers: &HeaderMap) {
        let state = w3c.trace.tracestate().to_owned();
        if !remote.trace.otel.has_decision() && !w3c.trace.otel.is_empty() {
            remote.trace.otel = w3c.trace.otel;
        }
        let state = compose_tracestate(
            &remote.origin,
            &format!("{:016x}", remote.span_id),
            &remote.trace,
            &state,
        );
        remote.trace.set_propagating(TRACESTATE, state);

        if remote.span_id != w3c.span_id
            && self.extract.contains(&Style::Datadog)
            && let Ok(datadog) = self.extract_datadog(headers)
        {
            remote.span_id = w3c.span_id;
            remote.reparent_id = if w3c.reparent_id.is_empty() {
                format!("{:016x}", datadog.span_id)
            } else {
                w3c.reparent_id
            };
        }
    }

    fn extract_datadog(&self, headers: &HeaderMap) -> Extracted {
        let mut remote = Remote::default();
        let mut baggage = OtBaggage::default();

        for (key, value) in headers {
            let value = text(value);
            match key.as_str() {
                TRACE_ID => remote.trace_id.lower = parse_decimal(&value).ok_or(Corrupted)?,
                PARENT_ID => remote.span_id = parse_decimal(&value).ok_or(Corrupted)?,
                PRIORITY => {
                    let priority = value.parse().map_err(|_| Corrupted)?;
                    remote.trace.set_priority(priority, SamplerName::Unknown);
                }
                ORIGIN => remote.origin = value.into_owned(),
                TAGS => self.extract_tags(&mut remote.trace, &value),
                key => baggage.add(key, &value),
            }
        }

        match remote
            .trace
            .propagating
            .get(TRACE_ID_128)
            .filter(|id| id.len() == 16 && is_lower_hex(id))
            .and_then(|id| parse_hex(id))
        {
            Some(upper) => remote.trace_id.upper = upper,
            None => {
                remote.trace.propagating.remove(TRACE_ID_128);
            }
        }

        if remote.trace_id.is_empty() || (remote.span_id == 0 && remote.origin != "synthetics") {
            return Err(NotFound);
        }
        remote.baggage = baggage.items;
        Ok(remote)
    }

    fn extract_tags(&self, trace: &mut Trace, value: &str) {
        if self.max_tags_len == 0 {
            return;
        }

        let mut lost = |reason: &str| {
            trace
                .tags
                .insert(PROPAGATION_ERROR.to_owned(), reason.to_owned());
        };
        if value.len() > self.max_tags_len {
            warn(format_args!(
                "Did not extract {TAGS}, size limit exceeded: {}. \
                 Incoming tags will not be propagated further.",
                self.max_tags_len
            ));
            lost("extract_max_size");
            return;
        }

        trace.propagating = parse_tags(value).unwrap_or_else(|| {
            warn(format_args!(
                "Did not extract \"{TAGS}\": invalid format. \
                 Incoming tags will not be propagated further."
            ));
            lost("decoding_error");
            BTreeMap::new()
        });
    }

    pub(crate) fn inject(&self, span: &Local<'_>, trace: &mut Trace, headers: &mut HeaderMap) {
        for style in &self.inject {
            match style {
                Style::Datadog => self.inject_datadog(span, trace, headers),
                Style::TraceContext => inject_trace_context(span, trace, headers),
                Style::Baggage => inject_baggage(span, headers),
                Style::B3Multi => inject_b3_multi(span, trace, headers),
                Style::B3Single => inject_b3_single(span, trace, headers),
            }
        }
    }

    fn inject_datadog(&self, span: &Local<'_>, trace: &mut Trace, headers: &mut HeaderMap) {
        trace.sync_trace_id(span.trace_id);
        set(headers, TRACE_ID, &span.trace_id.lower.to_string());
        set(headers, PARENT_ID, &span.span_id.to_string());
        if let Some(priority) = trace.priority() {
            set(headers, PRIORITY, &priority.to_string());
        }
        if !span.origin.is_empty() {
            set(headers, ORIGIN, span.origin);
        }

        let mut bytes = 0;
        for (key, value) in span.baggage.iter().take(BAGGAGE_MAX_ITEMS) {
            let name = format!("{BAGGAGE_PREFIX}{}", encode(key, KEY_SYMBOLS));
            let value = encode(value, VALUE_SYMBOLS);
            bytes += name.len() + value.len();
            if bytes > BAGGAGE_MAX_BYTES {
                break;
            }
            set(headers, &name, &value);
        }

        if self.max_tags_len > 0 {
            let tags = self.join_tags(trace);
            if !tags.is_empty() {
                set(headers, TAGS, &tags);
            }
        }
    }

    fn join_tags(&self, trace: &mut Trace) -> String {
        let mut res = String::new();
        let mut lost = None;

        for (key, value) in &trace.propagating {
            if key == TRACESTATE || key == TRACEPARENT {
                continue;
            }
            if !is_valid_tag(key, value) {
                warn(format_args!(
                    "Won't propagate tag {key:?}: it is empty or has an invalid character"
                ));
                lost = Some("encoding_error");
                continue;
            }
            let len = res.len() + key.len() + value.len();
            if len > self.max_tags_len {
                warn(format_args!(
                    "Won't propagate tag {key:?}: {value:?} length is ({len}) \
                     which exceeds the maximum len of ({}).",
                    self.max_tags_len
                ));
                res.clear();
                lost = Some("inject_max_size");
                break;
            }
            if !res.is_empty() {
                res.push(',');
            }
            res.push_str(key);
            res.push('=');
            res.push_str(value);
        }

        if let Some(reason) = lost {
            trace
                .tags
                .insert(PROPAGATION_ERROR.to_owned(), reason.to_owned());
        }
        res
    }
}

fn text(value: &HeaderValue) -> Cow<'_, str> {
    String::from_utf8_lossy(value.as_bytes())
}

/// Skips what cannot be a header.
fn set(headers: &mut HeaderMap, name: &str, value: &str) {
    if let (Ok(name), Ok(value)) = (
        HeaderName::from_bytes(name.as_bytes()),
        HeaderValue::from_bytes(value.as_bytes()),
    ) {
        headers.insert(name, value);
    }
}

/// Go `strconv.ParseUint`, which does not take a plus. A negative number wraps.
fn parse_decimal(s: &str) -> Option<u64> {
    if s.starts_with('-') {
        s.parse::<i64>().ok().map(|v| v as u64)
    } else if s.starts_with('+') {
        None
    } else {
        s.parse().ok()
    }
}

fn parse_hex(s: &str) -> Option<u64> {
    if s.starts_with('+') {
        return None;
    }
    u64::from_str_radix(s, 16).ok()
}

/// Parses `key=value,key=value`.
fn parse_tags(s: &str) -> Option<BTreeMap<String, String>> {
    if s.is_empty() {
        return Some(BTreeMap::new());
    }
    s.split(',')
        .map(|tag| {
            let (key, value) = tag.split_once('=')?;
            (!key.is_empty() && !value.is_empty()).then(|| (key.to_owned(), value.to_owned()))
        })
        .collect()
}

fn is_valid_tag(key: &str, value: &str) -> bool {
    let printable = |c: char| matches!(c, ' '..='~') && c != ',';
    !key.is_empty()
        && key.chars().all(|c| printable(c) && c != ' ' && c != '=')
        && !value.is_empty()
        && value.chars().all(printable)
}

/// Keeps the last 128 bits of a hexadecimal ID.
fn parse_trace_id(id: &mut TraceId, s: &str) -> Result<(), ExtractError> {
    if !s.is_ascii() {
        return Err(Corrupted);
    }
    let s = s[s.len().saturating_sub(32)..].trim_start_matches('0');
    let (upper, lower) = s.split_at(s.len().saturating_sub(16));
    if let Some(upper) = parse_hex(upper) {
        id.upper = upper;
    }
    let lower = parse_hex(lower);
    id.lower = lower.unwrap_or_default();
    lower.map(|_| ()).ok_or(Corrupted)
}

/// The baggage of OpenTracing, one item in a header.
#[derive(Default)]
struct OtBaggage {
    items: Baggage,
    bytes: usize,
    warned: bool,
}

impl OtBaggage {
    fn add(&mut self, header: &str, value: &str) {
        let Some(key) = header.strip_prefix(BAGGAGE_PREFIX) else {
            return;
        };
        let bytes = key.len() + value.len();
        if self.items.len() >= BAGGAGE_MAX_ITEMS || self.bytes + bytes > BAGGAGE_MAX_BYTES {
            if !std::mem::replace(&mut self.warned, true) {
                warn("baggage limit exceeded, dropping remaining ot-baggage-* items");
            }
            return;
        }
        self.items.insert(unescape(key), unescape(value));
        self.bytes += bytes;
    }
}

/// Go `url.QueryUnescape`, with an empty string for a broken value.
fn unescape(s: &str) -> String {
    let is_broken = s
        .split('%')
        .skip(1)
        .any(|part| part.len() < 2 || !part.as_bytes()[..2].iter().all(u8::is_ascii_hexdigit));
    if is_broken {
        return String::new();
    }
    let s = s.replace('+', " ");
    percent_decode_str(&s).decode_utf8_lossy().into_owned()
}

/// The characters that stay as they are, together with letters and digits.
const KEY_SYMBOLS: &str = "!#$%&'*+-.^_`|~";
const VALUE_SYMBOLS: &str = "!#$%&'()*+-./:<>?@[]^_`{|}~";

fn encode(s: &str, symbols: &str) -> String {
    let mut res = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() || symbols.contains(c) {
            res.push(c);
        } else if c == ' ' {
            res.push('+');
        } else {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                res.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    res
}

fn extract_baggage(headers: &HeaderMap) -> Baggage {
    let mut res = Baggage::new();
    let Some(header) = headers.get_all(BAGGAGE).iter().next_back().map(text) else {
        return res;
    };
    if header.is_empty() {
        return res;
    }

    let mut bytes = 0;
    for (i, item) in header.split(',').enumerate() {
        bytes += item.len() + usize::from(i > 0);
        if i >= BAGGAGE_MAX_ITEMS || bytes > BAGGAGE_MAX_BYTES {
            warn("baggage limit exceeded, dropping remaining items");
            break;
        }
        let (key, value) = item.split_once('=').unwrap_or_default();
        let (key, value) = (key.trim(), value.trim());
        if key.is_empty() || value.is_empty() {
            warn(format_args!(
                "invalid baggage item: {item:?}, dropping entire header"
            ));
            return Baggage::new();
        }
        res.insert(unescape(key), unescape(value));
    }
    res
}

fn inject_baggage(span: &Local<'_>, headers: &mut HeaderMap) {
    let mut res = String::new();
    for (key, value) in span.baggage.iter().take(BAGGAGE_MAX_ITEMS) {
        let separator = if res.is_empty() { "" } else { "," };
        let item = format!(
            "{separator}{}={}",
            encode(key, KEY_SYMBOLS),
            encode(value, VALUE_SYMBOLS)
        );
        if res.len() + item.len() > BAGGAGE_MAX_BYTES {
            break;
        }
        res.push_str(&item);
    }
    if !res.is_empty() {
        set(headers, BAGGAGE, &res);
    }
}

fn b3_trace_id(id: TraceId) -> String {
    if id.upper == 0 {
        format!("{:016x}", id.lower)
    } else {
        id.hex()
    }
}

fn b3_sampled(trace: &Trace) -> Option<&'static str> {
    trace.priority().map(|priority| {
        if priority >= PRIORITY_AUTO_KEEP {
            "1"
        } else {
            "0"
        }
    })
}

fn b3_found(remote: Remote) -> Extracted {
    if remote.trace_id.is_empty() || remote.span_id == 0 {
        return Err(NotFound);
    }
    Ok(remote)
}

fn extract_b3_multi(headers: &HeaderMap) -> Extracted {
    let mut remote = Remote::default();
    for (key, value) in headers {
        let value = text(value);
        match key.as_str() {
            B3_TRACE_ID => {
                let _ = parse_trace_id(&mut remote.trace_id, &value);
            }
            B3_SPAN_ID => remote.span_id = parse_hex(&value).ok_or(Corrupted)?,
            B3_SAMPLED => {
                let priority = value.parse().map_err(|_| Corrupted)?;
                remote.trace.set_priority(priority, SamplerName::Unknown);
            }
            _ => {}
        }
    }
    b3_found(remote)
}

fn inject_b3_multi(span: &Local<'_>, trace: &Trace, headers: &mut HeaderMap) {
    set(headers, B3_TRACE_ID, &b3_trace_id(span.trace_id));
    set(headers, B3_SPAN_ID, &format!("{:016x}", span.span_id));
    if let Some(sampled) = b3_sampled(trace) {
        set(headers, B3_SAMPLED, sampled);
    }
}

fn extract_b3_single(headers: &HeaderMap) -> Extracted {
    let mut remote = Remote::default();
    for value in headers.get_all(B3_SINGLE) {
        let value = text(value);
        let mut parts = value.split('-');
        let (Some(trace_id), Some(span_id)) = (parts.next(), parts.next()) else {
            return Err(Corrupted);
        };
        parse_trace_id(&mut remote.trace_id, trace_id)?;
        remote.span_id = parse_hex(span_id).ok_or(Corrupted)?;
        let priority = match parts.next() {
            None | Some("") => continue,
            Some("1" | "d") => PRIORITY_AUTO_KEEP,
            Some("0") => 0,
            Some(_) => return Err(Corrupted),
        };
        remote.trace.set_priority(priority, SamplerName::Unknown);
    }
    b3_found(remote)
}

fn inject_b3_single(span: &Local<'_>, trace: &Trace, headers: &mut HeaderMap) {
    let mut value = format!("{}-{:016x}", b3_trace_id(span.trace_id), span.span_id);
    if let Some(sampled) = b3_sampled(trace) {
        value.push('-');
        value.push_str(sampled);
    }
    set(headers, B3_SINGLE, &value);
}

fn extract_trace_context(headers: &HeaderMap) -> Extracted {
    let mut parent = Cow::Borrowed("");
    let mut state = Cow::Borrowed("");
    let mut baggage = OtBaggage::default();
    for (key, value) in headers {
        let value = text(value);
        match key.as_str() {
            TRACEPARENT if !parent.is_empty() => return Err(Corrupted),
            TRACEPARENT => parent = value,
            TRACESTATE => state = value,
            key => baggage.add(key, &value),
        }
    }

    let mut remote = parse_traceparent(&parent)?;
    parse_tracestate(&mut remote, &state);
    remote.baggage = baggage.items;
    Ok(remote)
}

fn parse_traceparent(header: &str) -> Extracted {
    fn trim(s: &str) -> &str {
        s.trim_matches(['_', '-', '\t', ' ', '\n'])
    }
    fn is_hex(s: &str, len: usize) -> bool {
        s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
    }

    let header = header.trim_matches(['\t', ' ', '-']);
    if header.is_empty() {
        return Err(NotFound);
    }
    let mut parts = header.splitn(5, '-');
    let (55.., Some(version), Some(trace_id), Some(span_id), Some(flags)) = (
        header.len(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return Err(Corrupted);
    };

    let (version, trace_id, span_id) = (trim(version), trim(trace_id), trim(span_id));
    if !is_hex(version, 2)
        || version.eq_ignore_ascii_case("ff")
        || (version == "00" && header.len() != 55)
        || !is_hex(trace_id, 32)
        || !is_hex(span_id, 16)
    {
        return Err(Corrupted);
    }

    let mut remote = Remote::default();
    parse_trace_id(&mut remote.trace_id, trace_id)?;
    remote.span_id = parse_hex(span_id).ok_or(Corrupted)?;
    if remote.span_id == 0 {
        return Err(NotFound);
    }
    let flags = i8::from_str_radix(flags, 16).map_err(|_| Corrupted)?;
    remote
        .trace
        .set_priority(i64::from(flags & 1), SamplerName::Unknown);
    Ok(remote)
}

fn is_oversized(member: &str) -> bool {
    let limit = if member.starts_with("dd=") {
        DD_MEMBER_MAX_SIZE
    } else {
        MEMBER_MAX_SIZE
    };
    member.len() > limit
}

fn trim_member(member: &str) -> &str {
    member.trim_matches(['\t', ' '])
}

fn parse_tracestate(remote: &mut Remote, header: &str) {
    if header.is_empty() {
        return;
    }
    if header.len() > TRACESTATE_MAX_SIZE {
        warn(format_args!(
            "tracestate header exceeds the maximum size ({TRACESTATE_MAX_SIZE}), dropping it"
        ));
        return;
    }

    let mut clean = true;
    for member in header.split(',').map(trim_member) {
        if let Some(value) = member.strip_prefix("ot=") {
            let otel = OtelState::parse(value);
            if !otel.is_empty() {
                remote.trace.otel = otel;
            }
            continue;
        }
        let dd = member.strip_prefix("dd=");
        if is_oversized(member) {
            clean = false;
            if dd.is_some() {
                break;
            }
        } else if let Some(value) = dd {
            parse_dd_member(remote, value);
        }
    }

    let state = if clean {
        header.to_owned()
    } else {
        let members: Vec<&str> = header
            .split(',')
            .filter(|member| !is_oversized(trim_member(member)))
            .collect();
        members.join(",")
    };
    if !state.is_empty() {
        remote.trace.set_propagating(TRACESTATE, state);
    }
}

fn parse_dd_member(remote: &mut Remote, value: &str) {
    let trace = &mut remote.trace;
    let mut drop_decision_maker = false;

    for item in value.split(';') {
        let Some((key, value)) = item.split_once(':') else {
            continue;
        };
        match key {
            "o" => remote.origin = value.replace('~', "="),
            "s" => {
                let Ok(state) = value.parse::<i64>() else {
                    continue;
                };
                // The flag of `traceparent` is always known at this point.
                match (trace.priority().unwrap_or(0), state > 0) {
                    (1, true) | (0, false) => trace.set_priority(state, SamplerName::Unknown),
                    (1, false) => trace.set_priority(PRIORITY_AUTO_KEEP, SamplerName::Default),
                    (0, true) => {
                        trace.set_priority(0, SamplerName::Unknown);
                        drop_decision_maker = true;
                    }
                    _ => {}
                }
            }
            "p" => value.clone_into(&mut remote.reparent_id),
            _ if key.starts_with("t.dm") => {
                if !drop_decision_maker && !trace.propagating.contains_key(DECISION_MAKER) {
                    trace.set_propagating(DECISION_MAKER, value);
                }
            }
            _ => {
                if let Some(key) = key.strip_prefix("t.") {
                    trace.set_propagating(
                        format!("{PROPAGATING_PREFIX}{key}"),
                        value.replace('~', "="),
                    );
                }
            }
        }
    }
}

fn inject_trace_context(span: &Local<'_>, trace: &mut Trace, headers: &mut HeaderMap) {
    trace.sync_trace_id(span.trace_id);
    let flags = u8::from(trace.priority().is_some_and(|p| p >= PRIORITY_AUTO_KEEP));
    let id = format!("{:016x}", span.span_id);
    let parent = format!("00-{}-{id}-{flags:02}", span.trace_id.hex());
    set(headers, TRACEPARENT, &parent);
    let state = compose_tracestate(span.origin, &id, trace, trace.tracestate());
    set(headers, TRACESTATE, &state);
}

fn compose_tracestate(origin: &str, parent: &str, trace: &Trace, old: &str) -> String {
    let mut res = format!("dd=s:{}", trace.priority().unwrap_or(0));
    if !origin.is_empty() {
        res.push_str(";o:");
        res.push_str(&sanitize(origin, |c| match c {
            ' ' => None,
            c => sanitize_value(c),
        }));
    }
    res.push_str(";p:");
    res.push_str(parent);

    for (key, value) in &trace.propagating {
        let Some(key) = key.strip_prefix(PROPAGATING_PREFIX) else {
            continue;
        };
        let key = sanitize(key, |c| Some(if matches!(c, ',' | '=') { '_' } else { c }));
        let value = sanitize(value, sanitize_value);
        if res.len() + key.len() + value.len() + 4 > DD_MEMBER_MAX_SIZE {
            break;
        }
        res.push_str(&format!(";t.{key}:{value}"));
    }

    let mut members = 1;
    if !trace.otel.is_empty() {
        res.push_str(",ot=");
        trace.otel.write(&mut res);
        members += 1;
    }

    if old.is_empty() {
        return res;
    }
    for member in trim_member(old).split(',').map(trim_member) {
        if member.starts_with("dd=") || member.starts_with("ot=") || member.len() > MEMBER_MAX_SIZE
        {
            continue;
        }
        if res.len() + 1 + member.len() > TRACESTATE_MAX_SIZE || members == TRACESTATE_MAX_MEMBERS {
            break;
        }
        members += 1;
        res.push(',');
        res.push_str(member);
    }
    res
}

fn sanitize_value(c: char) -> Option<char> {
    Some(match c {
        ',' | ';' | '~' => '_',
        '=' => '~',
        c => c,
    })
}

/// Replaces a character by the result of `f`. A run of characters that are not
/// printable ASCII, or for which `f` gives `None`, becomes one `_`.
fn sanitize(s: &str, f: impl Fn(char) -> Option<char>) -> String {
    let mut res = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.chars() {
        let c = matches!(c, ' '..='~').then(|| f(c)).flatten();
        if c.is_some() || !in_run {
            res.push(c.unwrap_or('_'));
        }
        in_run = c.is_none();
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes() {
        assert_eq!(sanitize("a=b,\t\u{e9}c~;", sanitize_value), "a~b__c__");
        assert_eq!(sanitize("plain", sanitize_value), "plain");
    }

    #[test]
    fn escapes_baggage() {
        assert_eq!(encode(" a b,\u{e9}/ ", VALUE_SYMBOLS), "a+b%2C%C3%A9/");
        assert_eq!(encode("a/b", KEY_SYMBOLS), "a%2Fb");
        assert_eq!(unescape("a+b%2C%C3%A9"), "a b,\u{e9}");
        assert_eq!(unescape("a%2"), "");
        assert_eq!(unescape("a%zz"), "");
    }

    #[test]
    fn parses_ids() {
        assert_eq!(parse_decimal("-1"), Some(u64::MAX));
        assert_eq!(parse_decimal("+1"), None);
        assert_eq!(parse_decimal(""), None);
        assert_eq!(parse_hex("+1"), None);

        let mut id = TraceId::default();
        assert!(parse_trace_id(&mut id, &format!("ffff{:032x}", 5_u8)).is_ok());
        assert_eq!(id, TraceId { upper: 0, lower: 5 });
        assert!(parse_trace_id(&mut id, "00").is_err());
    }

    #[test]
    fn parses_tags() {
        let tags = |pairs: &[(&str, &str)]| {
            let own = |(k, v): &(&str, &str)| ((*k).to_owned(), (*v).to_owned());
            Some(pairs.iter().map(own).collect::<BTreeMap<_, _>>())
        };
        assert_eq!(parse_tags(""), tags(&[]));
        assert_eq!(parse_tags("a=b=c,d=e"), tags(&[("a", "b=c"), ("d", "e")]));
        for bad in ["a", "=a", "a=", "a=b,", ",a=b"] {
            assert_eq!(parse_tags(bad), None);
        }
    }
}
