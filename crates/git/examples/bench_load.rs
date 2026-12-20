//! Yükleme süresini ölçer: `cargo run --release -p gc-git --example bench_load -- <repo> [limit]`
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("repo yolu");
    let limit = args.next().and_then(|s| s.parse().ok()).unwrap_or(2000);
    for _ in 0..3 {
        let t = Instant::now();
        let s = gc_git::load(std::path::Path::new(&path), limit).unwrap();
        println!("load: {:?} ({} commit, {} branch)", t.elapsed(), s.commits.len(), s.branches.len());
    }
}
