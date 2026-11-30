use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

static FREED: AtomicUsize = AtomicUsize::new(0);
static DESTROYED: AtomicUsize = AtomicUsize::new(0);
static STARTED: AtomicUsize = AtomicUsize::new(0);
static CREATED: AtomicUsize = AtomicUsize::new(0);
static WRONG_THREAD: AtomicUsize = AtomicUsize::new(0);
static RELEASED: AtomicBool = AtomicBool::new(false);

struct Instance {
    count: u32,
    owner: std::thread::ThreadId,
}

#[repr(C)]
pub struct Buffer {
    data: *mut u8,
    len: usize,
}

unsafe fn reply(out: *mut Buffer, data: Vec<u8>) {
    let data = data.into_boxed_slice();
    let len = data.len();
    (*out) = Buffer {
        data: Box::into_raw(data) as *mut u8,
        len,
    };
}

#[no_mangle]
pub extern "C" fn vectrune_extension_abi_version() -> u32 {
    if cfg!(wrong_version) {
        2
    } else {
        1
    }
}

#[no_mangle]
pub unsafe extern "C" fn vectrune_extension_create(
    config: *const u8,
    len: usize,
    instance: *mut *mut c_void,
    response: *mut Buffer,
) -> i32 {
    CREATED.fetch_add(1, Ordering::SeqCst);
    let config = std::slice::from_raw_parts(config, len);
    if config == br#""fail""# {
        *instance = ptr::null_mut();
        reply(response, br#"{"message":"private error"}"#.to_vec());
        return 12;
    }
    if config == br#""null-instance""# {
        *instance = ptr::null_mut();
        reply(response, b"{}".to_vec());
        return 0;
    }
    if config == br#""slow-init""# {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    *instance = Box::into_raw(Box::new(Instance {
        count: 0,
        owner: std::thread::current().id(),
    }))
    .cast();
    if config == br#""invalid-init""# {
        reply(response, b"invalid".to_vec());
        return 0;
    }
    reply(response, b"{}".to_vec());
    0
}

#[cfg(not(missing_invoke))]
#[no_mangle]
pub unsafe extern "C" fn vectrune_extension_invoke(
    instance: *mut c_void,
    request: *const u8,
    len: usize,
    response: *mut Buffer,
) -> i32 {
    let instance = &mut *instance.cast::<Instance>();
    if instance.owner != std::thread::current().id() {
        WRONG_THREAD.fetch_add(1, Ordering::SeqCst);
    }
    STARTED.fetch_add(1, Ordering::SeqCst);
    match std::slice::from_raw_parts(request, len) {
        br#"{"action":"extension.execute","input":{"action":"sample.publish","input":{"message":"hello"}},"version":1}"# => {
            reply(response, br#"{"outcome":"acknowledged","result":{"accepted":true}}"#.to_vec());
            0
        }
        br#"{"action":"extension.execute","input":{"action":"kafka.publish","input":{"payload":"hello","topic":"events"}},"version":1}"#
        | br#"{"action":"extension.execute","input":{"action":"kafka.publish","input":{"key":"42","payload":"{\"email\":\"test@example.invalid\",\"id\":42,\"name\":\"Test order\",\"skus\":[{\"amount\":3,\"id\":1,\"price\":2}]}","topic":"events"}},"version":1}"# => {
            reply(response, br#"{"outcome":"acknowledged","result":{"partition":0,"offset":42}}"#.to_vec());
            0
        }
        br#"{"action":"extension.execute","input":{"action":"kafka.publish","input":{"payload":"unknown","topic":"events"}},"version":1}"# => {
            reply(response, br#"{"outcome":"unknown"}"#.to_vec());
            0
        }
        br#"{"action":"extension.poll","input":null,"version":1}"# if cfg!(source_package) => {
            let body = match instance.count {
                0 => br#"{"event":{"payload":"first"}}"#.as_slice(),
                1 => br#"{"event":{"payload":"second"}}"#.as_slice(),
                _ => b"null",
            };
            reply(response, body.to_vec());
            0
        }
        br#"{"action":"extension.ack","input":null,"version":1}"# if cfg!(source_package) => {
            instance.count += 1;
            reply(response, b"null".to_vec());
            0
        }
        br#"{"action":"extension.describe","input":null,"version":1}"# => {
            let body = if cfg!(no_execution_protocol) {
                br#"{"version":1,"owner":"kafka","sections":["Kafka"],"actions":["kafka.publish"]}"#.as_slice()
            } else if cfg!(source_package) {
                br#"{"version":1,"owner":"sample","sections":["SampleStream"],"actions":[],"sources":["SampleStream"],"execution":1}"#.as_slice()
            } else if cfg!(sample_package) {
                br#"{"version":1,"owner":"sample","sections":["Sender"],"actions":["sample.publish"],"execution":1}"#.as_slice()
            } else if cfg!(kafka_package) {
                br#"{"version":1,"owner":"kafka","sections":["Kafka"],"actions":["kafka.publish"],"execution":1}"#.as_slice()
            } else {
                br#"{"version":1,"owner":"kafka","sections":["Kafka"],"actions":["kafka.publish","sample.publish"],"execution":1}"#.as_slice()
            };
            reply(response, body.to_vec());
            0
        }
        br#"{"action":"kafka.publish","input":{"payload":"hello","topic":"events"},"version":1}"# => {
            reply(response, br#"{"partition":0,"offset":42}"#.to_vec());
            0
        }
        br#"{"action":"kafka.publish","input":{"payload":"unknown","topic":"events"},"version":1}"# => {
            reply(response, br#"{"error":"private detail"}"#.to_vec());
            5
        }
        br#"{"action":"sample.publish","input":{"message":"hello"},"version":1}"# => {
            instance.count += 1;
            reply(response, br#"{"accepted":true}"#.to_vec());
            0
        }
        br#"{"action":"sample.fail","input":null,"version":1}"# => {
            reply(
                response,
                br#"{"message":"private invocation detail"}"#.to_vec(),
            );
            17
        }
        br#"{"action":"sample.slow","input":null,"version":1}"# => {
            std::thread::sleep(std::time::Duration::from_millis(500));
            reply(response, b"null".to_vec());
            0
        }
        br#"{"action":"sample.gated","input":null,"version":1}"# => {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !RELEASED.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            reply(response, b"null".to_vec());
            0
        }
        br#"{"action":"sample.fast","input":null,"version":1}"#
        | br#"{"action":"other.work","input":null,"version":1}"# => {
            reply(response, br#"{"ok":true}"#.to_vec());
            0
        }
        br#""increment""# => {
            instance.count += 1;
            reply(response, instance.count.to_string().into_bytes());
            0
        }
        br#""slow""# => {
            std::thread::sleep(std::time::Duration::from_millis(500));
            instance.count += 1;
            reply(response, instance.count.to_string().into_bytes());
            0
        }
        br#""invalid""# => {
            reply(response, b"not-json".to_vec());
            0
        }
        br#""invalid-error""# => {
            reply(response, b"not-json".to_vec());
            19
        }
        br#""negative-error""# => {
            reply(
                response,
                br#"{"message":"private invocation detail"}"#.to_vec(),
            );
            -1
        }
        br#""oversized""# => {
            reply(response, vec![b' '; 8 * 1024 * 1024 + 1]);
            0
        }
        br#""null""# => {
            *response = Buffer {
                data: ptr::null_mut(),
                len: 1,
            };
            0
        }
        _ => {
            reply(
                response,
                br#"{"message":"private invocation detail"}"#.to_vec(),
            );
            17
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn vectrune_extension_free(buffer: Buffer) {
    FREED.fetch_add(1, Ordering::SeqCst);
    drop(Box::from_raw(ptr::slice_from_raw_parts_mut(
        buffer.data,
        buffer.len,
    )));
}

#[no_mangle]
pub unsafe extern "C" fn vectrune_extension_destroy(instance: *mut c_void) {
    DESTROYED.fetch_add(1, Ordering::SeqCst);
    let instance = Box::from_raw(instance.cast::<Instance>());
    if instance.owner != std::thread::current().id() {
        WRONG_THREAD.fetch_add(1, Ordering::SeqCst);
    }
    drop(instance);
}

#[no_mangle]
pub extern "C" fn fixture_freed() -> usize {
    FREED.load(Ordering::SeqCst)
}

#[no_mangle]
pub extern "C" fn fixture_destroyed() -> usize {
    DESTROYED.load(Ordering::SeqCst)
}

#[no_mangle]
pub extern "C" fn fixture_started() -> usize {
    STARTED.load(Ordering::SeqCst)
}

#[no_mangle]
pub extern "C" fn fixture_created() -> usize {
    CREATED.load(Ordering::SeqCst)
}

#[no_mangle]
pub extern "C" fn fixture_release() {
    RELEASED.store(true, Ordering::SeqCst);
}

#[no_mangle]
pub extern "C" fn fixture_wrong_thread() -> usize {
    WRONG_THREAD.load(Ordering::SeqCst)
}
