//! Alone in its process: the threads race for the first `init`.

mod common;

use std::sync::Barrier;
use std::thread;

use common::{empty_env, fixture};
use imgproxy_imagetype::Type;
use imgproxy_vips::{CleanupGuard, Config, Image};

#[test]
fn init_from_several_threads() {
    let barrier = Barrier::new(16);

    thread::scope(|scope| {
        for _ in 0..16 {
            scope.spawn(|| {
                barrier.wait();
                imgproxy_vips::init(Config::default(), &empty_env()).unwrap();

                let _cleanup = CleanupGuard::new();
                let mut img = Image::new();
                img.load(fixture("test1.png"), Type::Png, 1.0, 0, 1)
                    .unwrap();
                imgproxy_vips::init(Config::default(), &empty_env()).unwrap();
                img.copy_memory().unwrap();
            });
        }
    });

    let traced = || Config {
        leak_check: true,
        ..Config::default()
    };
    let mut img = Image::new();
    img.load(fixture("test1.png"), Type::Png, 1.0, 0, 1)
        .unwrap();
    let err = imgproxy_vips::init(traced(), &empty_env()).unwrap_err();
    assert!(err.to_string().contains("vips is in use"), "{err}");
    img.copy_memory().unwrap();
    img.clear();
    imgproxy_vips::init(traced(), &empty_env()).unwrap();
    img.load(fixture("test1.png"), Type::Png, 1.0, 0, 1)
        .unwrap();
}
