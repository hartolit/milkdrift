#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub id: String,
    pub start: u32,
    pub end: u32,
    pub score: u32,
}
