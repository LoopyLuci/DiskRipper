//! Benchmark harness (harness = false): runs the in-tree benchmarks and
//! prints a table. Run with: cargo bench -p diskripper-core

fn main() {
    let results = diskripper_core::benchmarks::run_benchmarks();
    println!(
        "{:<24} {:>12} {:>16} {:>10}",
        "benchmark", "duration_ms", "throughput_MiB/s", "iters"
    );
    for r in &results {
        println!(
            "{:<24} {:>12.2} {:>16.2} {:>10}",
            r.name, r.duration_ms, r.throughput_mbps, r.iterations
        );
    }
}
