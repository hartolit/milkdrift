pub fn total(items: &[(u32, u32)]) -> Option<u64> {
    let mut grand_total = 0u64;
    for &(price, quantity) in items {
        grand_total = grand_total.checked_add(u64::from(price) * u64::from(quantity))?;
    }
    Some(grand_total)
}
