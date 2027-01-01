mod planner;
mod reader;
mod types;
use std::cmp::Reverse;
use types::Slot;

fn oracle(slots: &[Slot], gap: u32) -> (u64, Vec<String>) {
    let mut best = (Reverse(0), 0, Vec::new());
    for subset in 1..1_usize << slots.len() {
        let mut selected: Vec<_> = slots
            .iter()
            .enumerate()
            .filter(|(i, _)| (1 << i) & subset != 0)
            .map(|(_, s)| s)
            .collect();
        selected.sort_by_key(|s| s.start);
        if selected.windows(2).any(|p| p[0].end + gap > p[1].start) {
            continue;
        }
        let score = selected.iter().map(|s| u64::from(s.score)).sum::<u64>();
        best = best.min((
            Reverse(score),
            selected.len(),
            selected.iter().map(|s| s.id.clone()).collect(),
        ));
    }
    (best.0.0, best.2)
}

#[test]
fn compare_every_subset() {
    let mut seed = 741_u64;
    let mut next = |n: u32| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as u32 % n
    };
    for trial in 0..2000 {
        let mut rows = String::from(" # session\r\n");
        let mut slots = vec![];
        let gap = next(6);
        for i in 0..next(10) {
            let start = next(36);
            let end = start + next(9) + 1;
            let score = if trial % 83 == 0 {
                u32::MAX
            } else {
                next(5) + 1
            };
            let id = format!("N{}", (i * 7 + trial) % 11);
            rows += &format!(" {id} , {start} , {end}, {score} \r\n");
            slots.push(Slot {
                id,
                start,
                end,
                score,
            });
        }
        let parsed = reader::parse(&rows).unwrap();
        assert_eq!(parsed, slots);
        assert_eq!(
            planner::plan(&parsed, gap),
            oracle(&slots, gap),
            "trial {trial}, gap {gap}, {rows:?}"
        );
    }
}

#[test]
fn rejects_bad_identifiers_and_times() {
    for s in [
        "a/b,0,1,1",
        "β,0,1,1",
        "_bad,0,1,1",
        "a,0,2,3\na,1,2,4",
        "a,0,1441,1",
        "a,1440,1440,1",
        "a,-1,50,5",
        "a,0,2,2.1",
    ] {
        assert!(reader::parse(s).is_err(), "{s:?}");
    }
}
