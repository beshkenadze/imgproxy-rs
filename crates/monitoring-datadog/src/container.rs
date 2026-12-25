//! How the agent finds the container of the process.

use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

const HOST_CGROUP_NAMESPACE_INODE: u64 = 0xEFFF_FFFB;

const UUID: &str = "[0-9a-f]{8}[-_][0-9a-f]{4}[-_][0-9a-f]{4}[-_][0-9a-f]{4}[-_][0-9a-f]{12}";
const SHORT_UUID: &str = "[0-9a-f]{8}(?:-[0-9a-f]{4}){4}$";
const HEX_ID: &str = "[0-9a-f]{64}";
const TASK_ID: &str = r"[0-9a-f]{32}-\d+";

static TRACER_ID: LazyLock<Regex> = LazyLock::new(|| {
    let ids = [UUID, SHORT_UUID, HEX_ID, TASK_ID].join("|");
    Regex::new(&format!("({ids})(?:.scope)?$")).expect("the pattern is constant")
});
static STATSD_ID: LazyLock<Regex> = LazyLock::new(|| {
    let ids = [UUID, HEX_ID, TASK_ID].join("|");
    Regex::new(&format!("({ids})(?:.scope)?$")).expect("the pattern is constant")
});
static MOUNT_ID: LazyLock<Regex> = LazyLock::new(|| {
    let ids = "[0-9a-f]{64}|[0-9a-f]{32}-\\d+|[0-9a-f]{8}(?:-[0-9a-f]{4}){4}$";
    Regex::new(&format!(r".*/([^\s/]+)/({ids})/[\S]*hostname")).expect("the pattern is constant")
});

pub(crate) struct Container {
    /// The ID that the tracer finds.
    pub(crate) id: Option<String>,
    /// `ci-` and the ID, or `in-` and the inode of the cgroup.
    pub(crate) entity_id: Option<String>,
    /// The ID or the entity ID that the client of DogStatsD finds.
    pub(crate) statsd_id: Option<String>,
}

pub(crate) fn detect() -> Container {
    let read = |path| std::fs::read_to_string(path).unwrap_or_default();
    let host_namespace = std::fs::metadata("/proc/self/ns/cgroup")
        .is_ok_and(|meta| meta.ino() == HOST_CGROUP_NAMESPACE_INODE);
    find(
        &read("/proc/self/cgroup"),
        &read("/proc/self/mountinfo"),
        Path::new("/sys/fs/cgroup"),
        host_namespace,
    )
}

fn find(cgroup: &str, mounts: &str, cgroup_root: &Path, host_namespace: bool) -> Container {
    let inode = (!host_namespace)
        .then(|| cgroup_inode(cgroup, cgroup_root))
        .flatten();
    let id = container_id(cgroup, &TRACER_ID);
    Container {
        entity_id: id
            .as_ref()
            .map(|id| format!("ci-{id}"))
            .or_else(|| inode.clone()),
        id,
        statsd_id: container_id(cgroup, &STATSD_ID)
            .or_else(|| mount_id(mounts))
            .or(inode),
    }
}

/// Parses the lines `HIERARCHY:CONTROLLERS:PATH`.
fn container_id(cgroup: &str, id: &Regex) -> Option<String> {
    cgroup.lines().find_map(|line| {
        let mut parts = line.splitn(3, ':');
        let hierarchy = parts.next()?;
        let path = parts.nth(1)?;
        if hierarchy.is_empty() || !hierarchy.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(id.captures(path)?[1].to_owned())
    })
}

fn mount_id(mounts: &str) -> Option<String> {
    mounts.lines().find_map(|line| {
        let found = MOUNT_ID.captures_iter(line).last()?;
        (&found[1] != "sandboxes").then(|| found[2].to_owned())
    })
}

fn cgroup_inode(cgroup: &str, root: &Path) -> Option<String> {
    ["memory", ""].into_iter().find_map(|controller| {
        let path = cgroup
            .lines()
            .filter_map(|line| match line.split(':').collect::<Vec<_>>()[..] {
                [_, name, path] if name == controller => Some(path),
                _ => None,
            })
            .next_back()?;
        let path = root.join(controller).join(path.trim_start_matches('/'));
        let inode = std::fs::metadata(path).ok()?.ino();
        Some(format!("in-{inode}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn finds_id() {
        let root = Path::new("/none");
        for (cgroup, want) in [
            (format!("bad\n10:memory:/docker/{ID}\n"), Some(ID)),
            (format!("0::/a.slice/crio-{ID}.scope"), Some(ID)),
            (
                "1:name=systemd:/ecs/0123456789abcdef0123456789abcdef-12".to_owned(),
                Some("0123456789abcdef0123456789abcdef-12"),
            ),
            ("0::/".to_owned(), None),
        ] {
            let c = find(&cgroup, "", root, true);
            assert_eq!(c.id.as_deref(), want);
            assert_eq!(c.entity_id, want.map(|id| format!("ci-{id}")));
            assert_eq!(c.statsd_id.as_deref(), want);
        }

        let mounts = format!(
            "1 2 0:1 /var/lib/containerd/sandboxes/{ID}/hostname /etc/hostname rw\n\
             1 2 0:1 /var/lib/docker/containers/{ID}/hostname /etc/hostname rw\n"
        );
        let c = find("0::/", &mounts, root, true);
        assert_eq!((c.id, c.entity_id), (None, None));
        assert_eq!(c.statsd_id.as_deref(), Some(ID));
    }

    #[test]
    fn finds_inode() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let inode = format!("in-{}", std::fs::metadata(root).unwrap().ino());

        let c = find("0::/", "", root, false);
        assert_eq!((c.id, c.entity_id), (None, Some(inode.clone())));
        assert_eq!(c.statsd_id, Some(inode));
        assert_eq!(find("0::/", "", root, true).entity_id, None);
    }
}
