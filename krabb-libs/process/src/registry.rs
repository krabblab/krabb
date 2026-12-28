//! Reads values of `HKEY_LOCAL_MACHINE`, whole and in every language. What `reg.exe` prints has only the
//! letters of the console's code page.

use std::io;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS};

use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_MULTI_SZ,
    RRF_RT_REG_SZ, RegGetValueW,
};

/// The texts of the value NAME in KEY: one, or each entry of a list. Variables in it stay as they are.
pub fn texts(key: &str, name: &str) -> io::Result<Option<Vec<String>>> {
    let kinds = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_RT_REG_MULTI_SZ | RRF_NOEXPAND;

    let Some(bytes) = read(key, name, kinds)? else {
        return Ok(None);
    };

    let units = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
    let units = units.collect::<Vec<_>>();
    let texts = units.split(|unit| *unit == 0).filter(|text| !text.is_empty());

    Ok(Some(texts.map(String::from_utf16_lossy).collect()))
}

/// The number that the value NAME in KEY has.
pub fn number(key: &str, name: &str) -> io::Result<Option<u32>> {
    let bytes = read(key, name, RRF_RT_REG_DWORD)?;

    Ok(bytes.and_then(|bytes| bytes.try_into().ok()).map(u32::from_le_bytes))
}

fn read(key: &str, name: &str, kinds: u32) -> io::Result<Option<Vec<u8>>> {
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let (key, name) = (wide(key), wide(name));

    let mut bytes = vec![0_u8; 1024];

    loop {
        let mut size = u32::try_from(bytes.len()).map_err(io::Error::other)?;

        // SAFETY: Both names end with a zero, and `size` is how much room `bytes` has.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                kinds,
                std::ptr::null_mut(),
                bytes.as_mut_ptr().cast(),
                &mut size,
            )
        };

        match status {
            ERROR_SUCCESS => {
                bytes.truncate(size as usize);

                return Ok(Some(bytes));
            }

            ERROR_FILE_NOT_FOUND => return Ok(None),

            // It can grow between two calls, so it gets more room than it asks for.
            ERROR_MORE_DATA => bytes.resize(size as usize * 2, 0),

            _ => return Err(io::Error::from_raw_os_error(status.cast_signed())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

    #[test]
    fn values_are_read_with_their_kind() {
        let root = texts(WINDOWS, "SystemRoot").unwrap().unwrap();

        assert_eq!(root.len(), 1);
        assert!(std::path::Path::new(&root[0]).is_dir(), "{root:?}");
        assert!(number(WINDOWS, "CurrentMajorVersionNumber").unwrap().unwrap() >= 10);

        // Every service has a path, with its variables still in it.
        let service = texts(r"SYSTEM\CurrentControlSet\Services\Schedule", "ImagePath").unwrap();

        assert!(service.unwrap()[0].contains('%'));

        assert_eq!(texts(WINDOWS, "Krabb Has No Such Value").unwrap(), None);
        assert_eq!(number(r"SOFTWARE\Krabb Has No Such Key", "Start").unwrap(), None);
        assert!(number(WINDOWS, "SystemRoot").is_err());
    }
}
