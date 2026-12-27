//! The in-process native transport: load a dynamic library and call it directly.
//!
//! This is the "fast path" — no subprocess, no pipe. The host dlopen's the
//! module, checks its ABI version, and calls its exported functions. The module
//! can call back into the host (to reach other modules via the broker) through a
//! trampoline we hand it at init time. Everything crosses the boundary as JSON
//! bytes via the sink pattern documented in [`limen_proto::abi`].
//!
//! Calls into a given module are serialized by a `Mutex`, so a module need not
//! be internally thread-safe. (One caveat: a module that re-enters *itself*
//! through the broker while a call is in flight would deadlock on that mutex —
//! cross-module calls are fine.)

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context, Result};
use libloading::{Library, Symbol};
use limen_proto::abi::{
    AbiVersionFn, ModuleCallFn, ModuleInitFn, ModuleShutdownFn, SinkFn, ABI_VERSION,
    SYM_ABI_VERSION, SYM_CALL, SYM_INIT, SYM_SHUTDOWN,
};
use limen_proto::rpc::INTERNAL_ERROR;
use limen_proto::RpcError;
use serde_json::Value;

use crate::module::{IncomingHandler, Module};

/// Passed to the module as `host_ctx`; the trampoline recovers it to route
/// module→host calls through the shared handler.
struct HostCtx {
    handler: Arc<IncomingHandler>,
}

/// Makes the opaque module handle `Send + Sync`. Justified because every call
/// into the module is serialized by [`NativeModule::lock`].
struct Handle(*mut c_void);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

/// Monotonic per-process counter giving each library load a unique filename.
static LOAD_SEQ: AtomicU64 = AtomicU64::new(0);

/// Copy the module's library to a unique, private path and return it, so the
/// caller `dlopen`s the **copy** rather than the canonical file. `dlopen` dedupes
/// by path, so re-opening the canonical path after an update would map the *old*
/// code; loading a fresh, uniquely-named copy always maps the new code — this is
/// what lets a native module update **without an app restart**. It also keeps the
/// canonical file unlocked (on Windows the updater can then overwrite it).
///
/// The copy is code that is about to be run, and the temp directory is, on
/// a machine with other users, everybody's. So it goes into a directory
/// made for this one load, by a call that fails if anything of that name is
/// there already, and that nobody but this user can enter: never into one
/// of a fixed name, which another user could have made first — theirs to
/// write to, or a link to somewhere else.
fn stage_copy(name: &str, lib_path: &str) -> Result<PathBuf> {
    stage_copy_in(&std::env::temp_dir(), name, lib_path)
}

/// [`stage_copy`], under `base`.
fn stage_copy_in(base: &Path, name: &str, lib_path: &str) -> Result<PathBuf> {
    let src = Path::new(lib_path);
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("so");
    let mut made = None;
    // A name that is taken is not used, whoever took it: the next one is.
    for _ in 0..64 {
        let seq = LOAD_SEQ.fetch_add(1, Ordering::Relaxed);
        let moment = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = base.join(format!(
            "limen-native-{}-{seq}-{moment:08x}",
            std::process::id()
        ));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&dir) {
            Ok(()) => {
                made = Some(dir);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(e).with_context(|| format!("creating native staging dir for {name}"));
            }
        }
    }
    let dir = made.with_context(|| format!("creating native staging dir for {name}"))?;
    // The file is called by the module's own name: of `org1/sysinfo`,
    // `sysinfo` — the directory is this load's alone.
    let file = name.rsplit('/').next().unwrap_or(name);
    let dst = dir.join(format!("{file}.{ext}"));
    if let Err(e) = std::fs::copy(src, &dst) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e).with_context(|| format!("staging native lib {name} from {lib_path}"));
    }
    Ok(dst)
}

pub struct NativeModule {
    name: String,
    handle: Handle,
    call_fn: ModuleCallFn,
    shutdown_fn: ModuleShutdownFn,
    shutdown_done: AtomicBool,
    lock: Mutex<()>,
    // Kept alive for the module's lifetime. `_host_ctx` must outlive the module
    // (the trampoline dereferences it); `_lib` must be dropped last (it unloads
    // the code). Declared after the call fields so Drop can run first.
    _host_ctx: Box<HostCtx>,
    _lib: Library,
}

impl NativeModule {
    /// dlopen `lib_path`, verify its ABI, initialize it, and return a handle.
    pub fn load(name: String, lib_path: &str, handler: Arc<IncomingHandler>) -> Result<Arc<Self>> {
        // Load a private per-load copy, never the canonical file (see
        // `stage_copy`) — this is what makes native updates hot-swap without a
        // restart.
        let staged = stage_copy(&name, lib_path)?;
        let lib = unsafe { Library::new(&staged) }
            .with_context(|| format!("loading native module {name} from {lib_path}"))?;
        // The mapping survives unlinking on Unix, so delete the copy right away to
        // self-clean. A loaded file stays locked on Windows; leave it for the OS
        // temp sweep.
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&staged);
            if let Some(dir) = staged.parent() {
                let _ = std::fs::remove_dir(dir);
            }
        }

        unsafe {
            let abi_version: Symbol<AbiVersionFn> = lib
                .get(SYM_ABI_VERSION)
                .with_context(|| format!("{name}: missing limen_abi_version"))?;
            let found = abi_version();
            if found != ABI_VERSION {
                bail!("native module {name} is ABI v{found}, host speaks v{ABI_VERSION}");
            }

            let init: Symbol<ModuleInitFn> = lib
                .get(SYM_INIT)
                .with_context(|| format!("{name}: missing limen_module_init"))?;
            let call_sym: Symbol<ModuleCallFn> = lib
                .get(SYM_CALL)
                .with_context(|| format!("{name}: missing limen_module_call"))?;
            let shutdown_sym: Symbol<ModuleShutdownFn> = lib
                .get(SYM_SHUTDOWN)
                .with_context(|| format!("{name}: missing limen_module_shutdown"))?;
            let call_fn = *call_sym;
            let shutdown_fn = *shutdown_sym;

            // Box the context so its address is stable, then hand its pointer to
            // the module. We keep the Box in the struct to keep it alive.
            let host_ctx = Box::new(HostCtx { handler });
            let host_ctx_ptr = (&*host_ctx as *const HostCtx) as *mut c_void;

            let handle = init(host_ctx_ptr, host_call_trampoline);
            if handle.is_null() {
                bail!("native module {name}: limen_module_init returned null");
            }

            Ok(Arc::new(Self {
                name,
                handle: Handle(handle),
                call_fn,
                shutdown_fn,
                shutdown_done: AtomicBool::new(false),
                lock: Mutex::new(()),
                _host_ctx: host_ctx,
                _lib: lib,
            }))
        }
    }

    fn do_shutdown(&self) {
        if !self.shutdown_done.swap(true, Ordering::SeqCst) {
            let _guard = self.lock.lock().unwrap();
            unsafe { (self.shutdown_fn)(self.handle.0) };
        }
    }
}

impl Module for NativeModule {
    fn name(&self) -> &str {
        &self.name
    }

    fn call(&self, method: &str, params: Value) -> std::result::Result<Value, RpcError> {
        let params_bytes = serde_json::to_vec(&params)
            .map_err(|e| RpcError::new(INTERNAL_ERROR, format!("serialize params: {e}")))?;

        let mut captured: Option<(i32, Vec<u8>)> = None;
        {
            let _guard = self.lock.lock().unwrap();
            unsafe {
                (self.call_fn)(
                    self.handle.0,
                    method.as_ptr(),
                    method.len(),
                    params_bytes.as_ptr(),
                    params_bytes.len(),
                    capture_sink,
                    (&mut captured as *mut Option<(i32, Vec<u8>)>) as *mut c_void,
                );
            }
        }

        match captured {
            Some((0, bytes)) => serde_json::from_slice(&bytes)
                .map_err(|e| RpcError::new(INTERNAL_ERROR, format!("decode result: {e}"))),
            Some((_, bytes)) => Err(serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| RpcError::new(INTERNAL_ERROR, "native module error"))),
            None => Err(RpcError::new(
                INTERNAL_ERROR,
                format!("native module {} produced no result", self.name),
            )),
        }
    }

    fn notify(&self, method: &str, params: Value) {
        // In-process: just invoke and discard the result.
        let _ = self.call(method, params);
    }

    fn shutdown(&self) {
        self.do_shutdown();
    }
}

impl Drop for NativeModule {
    fn drop(&mut self) {
        // Ensure the module tears down before its library is unloaded.
        self.do_shutdown();
    }
}

/// Sink used by [`NativeModule::call`] to capture the module's result bytes.
unsafe extern "C" fn capture_sink(ctx: *mut c_void, is_error: i32, ptr: *const u8, len: usize) { unsafe {
    let out = &mut *(ctx as *mut Option<(i32, Vec<u8>)>);
    *out = Some((is_error, bytes(ptr, len).to_vec()));
}}

/// Handed to the module as its `host_call`. Recovers the [`HostCtx`], runs the
/// shared handler, and returns the result through the module's sink.
unsafe extern "C" fn host_call_trampoline(
    host_ctx: *mut c_void,
    method_ptr: *const u8,
    method_len: usize,
    params_ptr: *const u8,
    params_len: usize,
    sink: SinkFn,
    sink_ctx: *mut c_void,
) { unsafe {
    let ctx = &*(host_ctx as *const HostCtx);
    let method = String::from_utf8_lossy(bytes(method_ptr, method_len)).into_owned();
    let params: Value = serde_json::from_slice(bytes(params_ptr, params_len)).unwrap_or(Value::Null);

    let (is_error, out) = match (ctx.handler)(&method, params) {
        Ok(v) => (0, serde_json::to_vec(&v).unwrap_or_default()),
        Err(e) => (1, serde_json::to_vec(&e).unwrap_or_default()),
    };
    sink(sink_ctx, is_error, out.as_ptr(), out.len());
}}

unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] { unsafe {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    }
}}

#[cfg(test)]
mod staging_tests {
    use super::*;

    /// The copy that is loaded goes where nobody else can have put anything:
    /// not into a directory of a fixed name in the shared temp directory.
    #[cfg(unix)]
    #[test]
    fn a_library_is_staged_in_a_directory_of_this_load_alone() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("limen-stage-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let lib = base.join("libdemo.so");
        std::fs::write(&lib, b"the library").unwrap();
        // Another user was here first: the directory of the fixed name is
        // theirs, and leads somewhere else.
        std::os::unix::fs::symlink(&elsewhere, base.join("limen-native")).unwrap();

        let staged = stage_copy_in(&base, "demo", lib.to_str().unwrap()).unwrap();
        assert_eq!(std::fs::read(&staged).unwrap(), b"the library");
        assert_eq!(
            std::fs::read_dir(&elsewhere).unwrap().count(),
            0,
            "written through another's directory"
        );
        let dir = staged.parent().unwrap();
        assert_eq!(dir.parent().unwrap(), base);
        let meta = dir.symlink_metadata().unwrap();
        assert!(meta.file_type().is_dir());
        assert_eq!(meta.permissions().mode() & 0o777, 0o700);
        // Each load its own.
        let again = stage_copy_in(&base, "demo", lib.to_str().unwrap()).unwrap();
        assert_ne!(again.parent(), staged.parent());
        let _ = std::fs::remove_dir_all(&base);
    }
}
