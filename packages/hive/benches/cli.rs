// Cargo and nextest also discover this target during ordinary test runs.
#[cfg(target_os = "linux")]
#[path = "../tests/support/dolt_fixture.rs"]
mod dolt_fixture;
#[cfg(target_os = "linux")]
#[path = "cli/membership.rs"]
mod membership;

fn main() {
    if !std::env::args_os().any(|arg| arg == "--bench") {
        return;
    }
    #[cfg(target_os = "linux")]
    {
        let samples = std::env::var("HIVE_BENCH_SAMPLES")
            .unwrap_or_else(|_| "5".into())
            .parse::<std::num::NonZeroUsize>()
            .expect("HIVE_BENCH_SAMPLES must be a positive integer");
        for sample in 1..=samples.get() {
            println!("{}", membership::sample(sample));
        }
    }
    #[cfg(not(target_os = "linux"))]
    panic!("The owned Dolt workspace benchmark requires Linux");
}
