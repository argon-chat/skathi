pub(super) fn entry_label(id: usize) -> String {
    let name = super::abi::OPERATIONS.get(id).copied().unwrap_or("Unknown");
    format!("{name} ({id})")
}
