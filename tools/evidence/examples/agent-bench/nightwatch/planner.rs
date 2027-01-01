use crate::types::Slot;

pub fn plan(slots: &[Slot], gap: u32) -> (u64, Vec<String>) {
    let mut order = slots.to_vec();
    order.sort_by_key(|s| s.end);
    let mut best = vec![(0u64, Vec::<String>::new())];
    for (i, s) in order.iter().enumerate() {
        let n = order[..i].partition_point(|p| p.end + gap < s.start);
        let mut take = best[n].clone();
        take.0 += u64::from(s.score);
        take.1.push(s.id.clone());
        let skip = &best[i];
        let choose = take.0 > skip.0 || (take.0 == skip.0 && take.1 < skip.1);
        best.push(if choose { take } else { skip.clone() });
    }
    best.pop().unwrap()
}
