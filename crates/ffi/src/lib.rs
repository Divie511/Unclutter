use std::panic::catch_unwind;
use std::ptr;
use std::slice;

mod protocol;

const VERSION: u32 = 1;
const MAX_REQUEST_BYTES: usize = 1024 * 1024;

#[repr(C)]
pub struct UnclutterBuffer {
    pub data: *mut u8,
    pub len: usize,
}

impl UnclutterBuffer {
    fn new(bytes: Vec<u8>) -> Self {
        let bytes = bytes.into_boxed_slice();
        let len = bytes.len();
        let data = Box::into_raw(bytes).cast::<u8>();
        Self { data, len }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn unclutter_abi_version() -> u32 {
    VERSION
}

/// Executes one request and returns a Rust-owned, length-delimited UTF-8 JSON reply.
///
/// # Safety
///
/// For a non-null, nonempty input within the documented cap, `data` must point to
/// `len` initialized bytes in one readable allocation, valid until the call returns.
/// The caller must keep that memory unchanged during the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unclutter_execute(data: *const u8, len: usize) -> UnclutterBuffer {
    let reply = catch_unwind(|| {
        if len > MAX_REQUEST_BYTES {
            return protocol::Error::new("request_too_large", "Request exceeds 1 MiB.").reply();
        }
        if data.is_null() && len > 0 {
            return protocol::Error::new("invalid_request", "Missing request bytes.").reply();
        }
        let request = if len == 0 {
            &[]
        } else {
            // The caller guarantees the input allocation and lifetime.
            unsafe { slice::from_raw_parts(data, len) }
        };
        protocol::execute(request)
    })
    .unwrap_or_else(|_| protocol::Error::new("internal_error", "Rust command failed.").reply());
    UnclutterBuffer::new(reply)
}

/// Releases a response received from `unclutter_execute`.
///
/// # Safety
///
/// Pass the exact returned pointer and length once to the same loaded library.
/// Do not read the response after releasing it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unclutter_buffer_free(buffer: UnclutterBuffer) {
    if !buffer.data.is_null() {
        let bytes = ptr::slice_from_raw_parts_mut(buffer.data, buffer.len);
        // The pointer and length originate from Box<[u8]> in this library.
        unsafe { drop(Box::from_raw(bytes)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    unsafe fn read_and_free(buffer: UnclutterBuffer) -> Value {
        let reply = unsafe { slice::from_raw_parts(buffer.data, buffer.len) }.to_vec();
        unsafe { unclutter_buffer_free(buffer) };
        serde_json::from_slice(&reply).unwrap()
    }

    fn request(bytes: &[u8]) -> Value {
        let buffer = unsafe { unclutter_execute(bytes.as_ptr(), bytes.len()) };
        unsafe { read_and_free(buffer) }
    }

    #[test]
    fn releases_each_response_without_invalidating_other_responses() {
        let request = br#"{"version":1,"command":{"type":"protocol_info"}}"#;
        let first = unsafe { unclutter_execute(request.as_ptr(), request.len()) };
        let second = unsafe { unclutter_execute(request.as_ptr(), request.len()) };
        assert_ne!(first.data, second.data);
        assert_eq!(
            unsafe { read_and_free(first) }["result"]["abi_version"],
            unclutter_abi_version()
        );
        assert_eq!(unsafe { read_and_free(second) }["ok"], true);
    }

    #[test]
    fn rejects_malformed_and_oversized_inputs() {
        for input in [
            b"".as_slice(),
            b"{",
            b"\xff",
            br#"{"version":1,"command":{"type":"unknown"}}"#,
        ] {
            assert_eq!(request(input)["error"]["code"], "invalid_request");
        }
        let missing = unsafe { unclutter_execute(ptr::null(), 1) };
        assert_eq!(
            unsafe { read_and_free(missing) }["error"]["code"],
            "invalid_request"
        );
        let oversize = unsafe { unclutter_execute(ptr::null(), MAX_REQUEST_BYTES + 1) };
        assert_eq!(
            unsafe { read_and_free(oversize) }["error"]["code"],
            "request_too_large"
        );
        let incompatible = request(br#"{"version":2,"command":{"type":"future_command"}}"#);
        assert_eq!(incompatible["error"]["code"], "unsupported_version");
    }
}
