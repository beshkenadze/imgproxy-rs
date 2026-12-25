use std::env;
use std::path::PathBuf;

const SOURCES: [&str; 6] = [
    "csrc/vips.c",
    "csrc/source.c",
    "csrc/bmpload.c",
    "csrc/bmpsave.c",
    "csrc/icoload.c",
    "csrc/icosave.c",
];

/// The shim's functions, then the libvips and glib symbols called directly.
const FUNCTIONS: [&str; 72] = [
    "gif_resolution_limit",
    "unref_image",
    "unref_imgproxy_source",
    "vips_initialize",
    "vips_health",
    "vips_cleanup",
    "vips_error_go",
    "vips_unref_target",
    "vips_new_imgproxy_source",
    "vips_(jpeg|jxl|png|webp|gif|svg|heif|tiff|bmp|ico)load_source_go",
    "vips_(jpeg|jxl|png|webp|gif|heif|avif|tiff)save_go",
    "vips_(bmp|ico)save_target_go",
    "vips_fix_float_tiff",
    "vips_get_orientation",
    "vips_image_is_animated",
    "vips_image_remove_animation",
    "vips_image_get_array_int_go",
    "vips_image_set_array_int_go",
    "vips_cast_go",
    "vips_rad2float_go",
    "vips_resize_go",
    "vips_icc_backup",
    "vips_icc_restore",
    "vips_icc_import_go",
    "vips_icc_export_go",
    "vips_icc_transform_standard",
    "vips_icc_remove",
    "vips_colourspace_go",
    "vips_rot_go",
    "vips_flip_horizontal_go",
    "vips_flip_vertical_go",
    "vips_extract_area_go",
    "vips_smartcrop_go",
    "vips_trim",
    "vips_apply_filters",
    "vips_flatten_go",
    "vips_replicate_go",
    "vips_embed_go",
    "vips_apply_watermark",
    "vips_linecache_seq",
    "vips_arrayjoin_go",
    "vips_autorot_remove_angle",
    "vips_strip",
    "vips_strip_all",
    "g_free",
    "g_log",
    "g_log_set_handler",
    "vips_shutdown",
    "vips_cache_set_max",
    "vips_cache_set_max_mem",
    "vips_cache_set_trace",
    "vips_concurrency_set",
    "vips_leak_set",
    "vips_error_buffer_copy",
    "vips_type_find",
    "vips_target_new_to_memory",
    "vips_array_int_get_type",
    "vips_blob_get",
    "vips_blob_get_type",
    "vips_image_copy_memory",
    "vips_image_write_to_memory",
    "vips_image_get_blob",
    "vips_image_get_(coding|double|format|int|page_height|typeof)",
    "vips_image_guess_interpretation",
    "vips_image_hasalpha",
    "vips_image_set_blob_copy",
    "vips_image_set_double",
    "vips_image_set_int",
    "vips_tracked_get_allocs",
    "vips_tracked_get_mem",
    "vips_tracked_get_mem_highwater",
    "vips_image_get_(width|height|bands|interpretation)",
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=csrc");

    let vips = pkg_config::Config::new()
        .atleast_version("8.0")
        .probe("vips")
        .expect("libvips not found by pkg-config");

    // Last on the path, so that the real <vips/vips7compat.h> wins where
    // libvips installs it.
    let includes: Vec<PathBuf> = vips
        .include_paths
        .iter()
        .cloned()
        .chain([PathBuf::from("csrc/compat")])
        .collect();

    let mut build = cc::Build::new();
    build
        .files(SOURCES)
        .includes(&includes)
        .opt_level(3)
        .warnings(false);
    for (name, value) in &vips.defines {
        build.define(name, value.as_deref());
    }
    build.compile("imgproxy_vips_shim");

    println!("cargo:rustc-link-lib=m");

    let mut builder = bindgen::Builder::default()
        .header("csrc/vips.h")
        .clang_args(includes.iter().map(|p| format!("-I{}", p.display())))
        .clang_args(vips.defines.iter().map(|(name, value)| match value {
            Some(value) => format!("-D{name}={value}"),
            None => format!("-D{name}"),
        }))
        .rust_edition(bindgen::RustEdition::Edition2024)
        .generate_comments(false)
        .prepend_enum_name(false)
        .allowlist_type("VipsForeignWebpPreset|VipsInterpretation|VipsBandFormat|VipsCoding");
    for function in FUNCTIONS {
        builder = builder.allowlist_function(function);
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("bindings.rs");
    builder
        .generate()
        .expect("bindgen failed on csrc/vips.h")
        .write_to_file(out)
        .expect("can't write the bindings");
}
