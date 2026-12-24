//! Wire representation of a single operator-selected browser canvas JPEG.
use base64::{engine::general_purpose::STANDARD, Engine};

pub const TOOL: &str = "probe_window_snapshot";
pub const MAX_BYTES: usize = 192 * 1024;
const INVALID: &str = "Invalid window image / 窗口画面无效";

pub fn encode(bytes: &[u8]) -> Result<String, String> {
    check(bytes)?;
    Ok(STANDARD.encode(bytes))
}

pub fn validate_encoded(data: &str) -> Result<(), String> {
    if data.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err(INVALID.into());
    }
    check(&STANDARD.decode(data).map_err(|_| INVALID)?).map(|_| ())
}

/// Native desktop images include the coordinate system and a one-use input lease.
pub fn desktop_snapshot(raw: &str) -> Result<serde_json::Value, String> {
    if raw.len() > 300 * 1024 {
        return Err(INVALID.into());
    }
    let value: serde_json::Value = serde_json::from_str(raw).map_err(|_| INVALID)?;
    let data = value["image_base64"].as_str().ok_or(INVALID)?;
    if data.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err(INVALID.into());
    }
    let (width, height) = check(&STANDARD.decode(data).map_err(|_| INVALID)?)?;
    let frame = value["frame_id"].as_str().ok_or(INVALID)?;
    if frame.len() != 32
        || !frame.bytes().all(|b| b.is_ascii_hexdigit())
        || !value["window_id"]
            .as_u64()
            .is_some_and(|id| id > 0 && id <= u32::MAX as u64)
        || value["width"].as_u64() != Some(width as u64)
        || value["height"].as_u64() != Some(height as u64)
    {
        return Err(INVALID.into());
    }
    Ok(value)
}

fn check(bytes: &[u8]) -> Result<(u16, u16), String> {
    if bytes.len() > MAX_BYTES
        || !bytes.starts_with(&[0xff, 0xd8, 0xff])
        || !bytes.ends_with(&[0xff, 0xd9])
    {
        return Err(INVALID.into());
    }
    let mut decoder = jpeg_decoder::Decoder::new(bytes);
    decoder.read_info().map_err(|_| INVALID)?;
    let info = decoder.info().ok_or(INVALID)?;
    if !(1..=1920).contains(&info.width) || !(1..=1440).contains(&info.height) {
        return Err(INVALID.into());
    }
    Ok((info.width, info.height))
}
