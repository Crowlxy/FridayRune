pub(super) fn decode_text(bytes: &[u8]) -> Option<std::borrow::Cow<'_, str>> {
    let text = if let Some(bytes) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        std::str::from_utf8(bytes).ok()?.into()
    } else if let Some(bytes) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        encoding_rs::UTF_16LE.decode_without_bom_handling_and_without_replacement(bytes)?
    } else if let Some(bytes) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        encoding_rs::UTF_16BE.decode_without_bom_handling_and_without_replacement(bytes)?
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        text.into()
    } else {
        encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes)?
    };
    (!text
        .chars()
        .any(|c| (c.is_control() && !matches!(c, '\r' | '\n' | '\t')) || (''..='').contains(&c)))
    .then_some(text)
}
