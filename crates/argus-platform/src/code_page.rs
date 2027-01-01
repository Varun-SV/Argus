//! Text in the encoding that older Windows programs read and write, such as Windows-1252.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar, WideCharToMultiByte};

/// Read text of such a program. What is no text becomes a replacement character.
#[must_use]
pub fn decode(bytes: &[u8]) -> String {
    let Ok(length) = i32::try_from(bytes.len()) else {
        return String::from_utf8_lossy(bytes).into_owned();
    };
    let convert = |output: *mut u16, room: i32| {
        // SAFETY: the input has `length` bytes. The output has `room` units, or is null and
        // has none, and then only the length is asked for.
        #[allow(unsafe_code)]
        unsafe {
            MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), length, output, room)
        }
    };
    let text = twice(length, null_mut(), convert);
    text.map_or_else(
        || String::from_utf8_lossy(bytes).into_owned(),
        |text| String::from_utf16_lossy(&text),
    )
}

/// Write text for such a program. What the encoding doesn't have becomes `?`.
#[must_use]
pub fn encode(text: &str) -> Vec<u8> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let Ok(length) = i32::try_from(units.len()) else {
        return text.as_bytes().to_vec();
    };
    let convert = |output: *mut u8, room: i32| {
        // SAFETY: as in `decode`. The last two pointers may be null.
        #[allow(unsafe_code)]
        unsafe {
            WideCharToMultiByte(
                CP_ACP,
                0,
                units.as_ptr(),
                length,
                output,
                room,
                null(),
                null_mut(),
            )
        }
    };
    twice(length, null_mut(), convert).unwrap_or_else(|| text.as_bytes().to_vec())
}

/// Ask for the length, and then for the text. `None` if Windows refuses.
fn twice<T: Clone + Default>(
    length: i32,
    nothing: *mut T,
    convert: impl Fn(*mut T, i32) -> i32,
) -> Option<Vec<T>> {
    if length == 0 {
        return Some(Vec::new());
    }
    let room = convert(nothing, 0);
    let mut output = vec![T::default(); usize::try_from(room).ok().filter(|room| *room > 0)?];
    let written = convert(output.as_mut_ptr(), room);
    output.truncate(
        usize::try_from(written)
            .ok()
            .filter(|written| *written > 0)?,
    );
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn plain_text_stays() {
        assert_eq!(decode(&encode("argus > 1")), "argus > 1");
        assert_eq!((decode(b""), encode("")), (String::new(), Vec::new()));
        assert!(!encode("\u{1F600}").is_empty());
    }
}
