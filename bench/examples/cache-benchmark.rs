//! Cache and allocation patterns measured case by case.
//!
//! Not a `[[bench]]` target: build it with `cargo run --release --example cache-benchmark`,
//! or drive it through the runner with
//! `cargo airbug-bench run --program ./target/release/examples/cache-benchmark --output .airbug-bench/cache`.
//!
//! Each pair below touches the same number of bytes and does the same arithmetic per byte, so a
//! difference between the two cases is the access pattern or the allocation strategy, not workload size.
//! The allocator cases are the exception on purpose: there the allocation count is the variable.

use airbug_bench::{DropPolicy, Fixture, Seeded, Suite};

const BUFFER: usize = 64 * 1024;
const LAYOUT: usize = 1024 * 1024;

fn shuffled_order(len: usize, seed: u64) -> Vec<usize> {
    let mut rng = Seeded::new(seed);
    let mut order: Vec<usize> = (0..len).collect();
    for i in (1..len).rev() {
        order.swap(i, (rng.next_u64() as usize) % (i + 1));
    }
    order
}

fn bench_cache_patterns(suite: &mut Suite<'_>) {
    suite
        .bench_with_input(
            "sequential-warm",
            || (Seeded::new(42).bytes(BUFFER), ()),
            |(data, _)| {
                core::hint::black_box(data.iter().fold(0u64, |acc, b| acc.wrapping_add(*b as u64)))
            },
            DropPolicy::OutsideTiming,
        )
        .tag("cache")
        .tag("pattern")
        .parameter("pattern", "sequential");

    suite
        .bench_with_input(
            "random-scattered",
            || (Seeded::new(123).bytes(BUFFER), shuffled_order(BUFFER, 123)),
            |(data, order)| {
                core::hint::black_box(
                    order
                        .iter()
                        .fold(0u64, |acc, &i| acc.wrapping_add(data[i] as u64)),
                )
            },
            DropPolicy::OutsideTiming,
        )
        .tag("cache")
        .tag("pattern")
        .parameter("pattern", "random");

    suite
        .bench_fixture(
            "soa-pattern",
            Fixture::new(|| Seeded::new(456).bytes(LAYOUT)),
            |data| {
                let half = data.len() / 2;
                let (lo, hi) = data.split_at(half);
                let x = lo.iter().fold(0u64, |acc, b| acc.wrapping_add(*b as u64));
                let y = hi.iter().fold(0u64, |acc, b| acc.wrapping_add(*b as u64));
                core::hint::black_box(x.wrapping_add(y))
            },
        )
        .tag("layout")
        .tag("cache")
        .parameter("layout", "soa");

    suite
        .bench_fixture(
            "aos-pattern",
            Fixture::new(|| Seeded::new(456).bytes(LAYOUT)),
            |data| {
                let mut x = 0u64;
                let mut y = 0u64;
                for pair in data.as_chunks::<2>().0 {
                    x = x.wrapping_add(pair[0] as u64);
                    y = y.wrapping_add(pair[1] as u64);
                }
                core::hint::black_box(x.wrapping_add(y))
            },
        )
        .tag("layout")
        .tag("cache")
        .parameter("layout", "aos");
}

fn bench_allocation_patterns(suite: &mut Suite<'_>) {
    suite
        .bench_fixture(
            "arena-alloc-small",
            Fixture::new(|| Seeded::new(42).bytes(8192)),
            |data| {
                let mut chunks = Vec::with_capacity(data.len() / 8);
                for chunk in data.as_chunks::<8>().0 {
                    chunks.push(u64::from_ne_bytes(*chunk));
                }
                core::hint::black_box(chunks.iter().sum::<u64>())
            },
        )
        .tag("allocation")
        .parameter("allocations", "one");

    suite
        .bench_fixture(
            "heap-alloc-scattered",
            Fixture::new(|| Seeded::new(42).bytes(8192)),
            |data| {
                let mut chunks = Vec::with_capacity(data.len() / 8);
                for chunk in data.as_chunks::<8>().0 {
                    chunks.push(Box::new(u64::from_ne_bytes(*chunk)));
                }
                core::hint::black_box(chunks.iter().map(|value| **value).sum::<u64>())
            },
        )
        .tag("allocation")
        .parameter("allocations", "per-chunk");
}

fn bench_hash_functions(suite: &mut Suite<'_>) {
    const FNV_PRIME: u64 = 1099511628211;
    const FNV_OFFSET: u64 = 14695981039346656037;
    const CRC_POLY: u32 = 0xEDB8_8320;

    fn fnv1a(data: &[u8]) -> u64 {
        data.iter().fold(FNV_OFFSET, |hash, byte| {
            (hash ^ (*byte as u64)).wrapping_mul(FNV_PRIME)
        })
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in data {
            crc ^= *byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ CRC_POLY
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    suite
        .bench_fixture(
            "hash-fnv1a-small",
            Fixture::new(|| Seeded::new(42).bytes(256)),
            |data| core::hint::black_box(fnv1a(data)),
        )
        .tag("hash")
        .parameter("algorithm", "fnv1a")
        .parameter("size", "256");

    suite
        .bench_fixture(
            "hash-crc32-small",
            Fixture::new(|| Seeded::new(42).bytes(256)),
            |data| core::hint::black_box(crc32(data)),
        )
        .tag("hash")
        .parameter("algorithm", "crc32")
        .parameter("size", "256");

    suite
        .bench_fixture(
            "hash-fnv1a-large",
            Fixture::new(|| Seeded::new(42).bytes(4096)),
            |data| core::hint::black_box(fnv1a(data)),
        )
        .tag("hash")
        .parameter("algorithm", "fnv1a")
        .parameter("size", "4096");
}

fn main() -> airbug_bench::Result<()> {
    let mut suite = Suite::new("cache-benchmark");

    bench_cache_patterns(&mut suite);
    bench_allocation_patterns(&mut suite);
    bench_hash_functions(&mut suite);

    suite.main()
}
