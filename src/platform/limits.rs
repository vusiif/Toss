//! Limits a helper process puts on itself before it touches untrusted input.

/// Cap the memory this process may have, and let it die without a crash
/// dialog. Failure is not reported: the helper then works as before.
pub(crate) fn confine(bytes: u64) {
    native::confine(bytes);
}

#[cfg(unix)]
mod native {
    pub(super) fn confine(bytes: u64) {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `limit` is a valid structure for both calls.
        unsafe {
            if libc::getrlimit(libc::RLIMIT_AS, &mut limit) == 0 {
                // A lower limit set by the caller stays.
                limit.rlim_max = limit.rlim_max.min(bytes as libc::rlim_t);
                limit.rlim_cur = limit.rlim_cur.min(limit.rlim_max);
                libc::setrlimit(libc::RLIMIT_AS, &limit);
            }
            let none = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            libc::setrlimit(libc::RLIMIT_CORE, &none);
        }
    }
}

#[cfg(windows)]
mod native {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default)]
    struct BasicLimits {
        process_time: i64,
        job_time: i64,
        flags: u32,
        minimum_working_set: usize,
        maximum_working_set: usize,
        active_processes: u32,
        affinity: usize,
        priority: u32,
        scheduling: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimits {
        basic: BasicLimits,
        io: [u64; 6],
        process_memory: usize,
        job_memory: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }

    const EXTENDED_LIMITS: i32 = 9;
    const LIMIT_PROCESS_MEMORY: u32 = 0x100;
    const NO_CRASH_DIALOGS: u32 = 0x0001 | 0x0002;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            job: *mut c_void,
            class: i32,
            information: *const c_void,
            length: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn SetErrorMode(mode: u32) -> u32;
    }

    pub(super) fn confine(bytes: u64) {
        let mut limits = ExtendedLimits {
            process_memory: usize::try_from(bytes).unwrap_or(usize::MAX),
            ..ExtendedLimits::default()
        };
        limits.basic.flags = LIMIT_PROCESS_MEMORY;
        // SAFETY: `limits` has the documented layout and outlives the call.
        // The job handle is kept until the process ends, which closes it.
        unsafe {
            SetErrorMode(NO_CRASH_DIALOGS);
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if !job.is_null()
                && SetInformationJobObject(
                    job,
                    EXTENDED_LIMITS,
                    (&raw const limits).cast(),
                    size_of::<ExtendedLimits>() as u32,
                ) != 0
            {
                AssignProcessToJobObject(job, GetCurrentProcess());
            }
        }
    }
}
