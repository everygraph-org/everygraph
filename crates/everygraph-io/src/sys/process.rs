// SPDX-License-Identifier: Apache-2.0 OR MIT

#[cfg(any(windows, target_os = "macos"))]
use std::io;

/// The processor time the calling thread has used, user and system, in nanoseconds;
/// `None` where the platform does not say. Windows counts it in ticks of the scheduler
/// (about 15.6 ms), so a thread that ran less than a tick may read 0.
pub(crate) fn thread_cpu_ns() -> Option<u64> {
    #[cfg(unix)]
    {
        let mut t = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: a clock id and a live `timespec` to write.
        if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut t) } != 0 {
            return None;
        }
        let secs = u64::try_from(t.tv_sec).ok()?;
        let nanos = u64::try_from(t.tv_nsec).ok()?;
        secs.checked_mul(1_000_000_000)?.checked_add(nanos)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};

        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: no argument; the pseudo handle of the calling thread needs no closing.
        let thread = unsafe { GetCurrentThread() };
        // SAFETY: a live thread handle, and four live FILETIMEs to write.
        let got = unsafe { GetThreadTimes(thread, created, exited, kernel, user) };
        if got == 0 {
            return None;
        }
        // In units of 100 ns.
        let ticks = |t: &FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        (ticks(kernel) + ticks(user)).checked_mul(100)
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// What Windows states: the physical memory in all and available, the commit charge
/// the system has left, and the memory limits of the innermost job object the process
/// runs in, with what they leave ([`job_limit`]). Windows commits memory when it is
/// allocated, so an allocation beyond the commit charge or a job's limit fails at once:
/// the budget must stay below both. No public call reads the job that holds the
/// innermost one, so a limit set only on an outer job is not seen.
#[cfg(windows)]
pub(crate) fn windows_memory() -> io::Result<everygraph_core::SystemMemory> {
    use windows_sys::Win32::System::JobObjects::{
        IsProcessInJob, JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        QueryInformationJobObject,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    fn size<T>() -> u32 {
        u32::try_from(size_of::<T>()).expect("a small structure")
    }
    let mut status = MEMORYSTATUSEX {
        dwLength: size::<MEMORYSTATUSEX>(),
        ..MEMORYSTATUSEX::default()
    };
    // SAFETY: `status` is a live MEMORYSTATUSEX whose `dwLength` is its size.
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: no argument; the pseudo handle of the calling process needs no closing.
    let process = unsafe { GetCurrentProcess() };
    let mut in_job = 0;
    // SAFETY: a live process handle, a null job (any job), and a live `BOOL` to write.
    if unsafe { IsProcessInJob(process, std::ptr::null_mut(), &mut in_job) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut job = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    if in_job != 0 {
        // SAFETY: a null job handle asks for the job of the calling process; `job` is a
        // live structure of the size passed, and no return length is asked for.
        let read = unsafe {
            QueryInformationJobObject(
                std::ptr::null_mut(),
                JobObjectExtendedLimitInformation,
                (&raw mut job).cast(),
                size::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
                std::ptr::null_mut(),
            )
        };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let flags = job.BasicLimitInformation.LimitFlags;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size::<PROCESS_MEMORY_COUNTERS>(),
        ..PROCESS_MEMORY_COUNTERS::default()
    };
    // SAFETY: `counters` is a live structure whose `cb` is its size, as passed.
    if unsafe { K32GetProcessMemoryInfo(process, &mut counters, counters.cb) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let (limit, limit_available) = job_limit(
        (flags & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0).then_some(job.ProcessMemoryLimit as u64),
        (flags & JOB_OBJECT_LIMIT_JOB_MEMORY != 0).then_some(job.JobMemoryLimit as u64),
        counters.PagefileUsage as u64,
        job.PeakJobMemoryUsed as u64,
    );
    Ok(everygraph_core::SystemMemory::new(
        status.ullTotalPhys,
        status.ullAvailPhys,
        limit,
        limit_available,
    )
    .with_commit(status.ullAvailPageFile))
}

/// The tightest memory limit of a Windows job object and the least it leaves, from the
/// limit on each process of the job, the limit on the whole job, what this process has
/// committed and the most the job's processes have committed at once. A limit on each
/// process leaves that limit less this process's commit. A limit on the whole job leaves
/// it less the job's peak commit (`PeakJobMemoryUsed`): the job's current commit is not
/// in the documented API, and its peak is never below it. So what is left is never read
/// high, but a peak of a process that has ended lowers it until the job ends.
#[cfg(any(windows, test))]
pub(super) fn job_limit(
    process: Option<u64>,
    job: Option<u64>,
    committed: u64,
    job_peak: u64,
) -> (Option<u64>, Option<u64>) {
    let limit = [process, job].into_iter().flatten().min();
    let left = [
        process.map(|l| l.saturating_sub(committed)),
        job.map(|l| l.saturating_sub(job_peak)),
    ]
    .into_iter()
    .flatten()
    .min();
    (limit, left)
}

/// The most commit charge this process has held (`PeakPagefileUsage` of
/// `GetProcessMemoryInfo`): the private memory Windows promised it, which a job's limit
/// on each process bounds.
#[cfg(windows)]
pub(crate) fn windows_peak_commit() -> io::Result<u64> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS>()).expect("a small structure"),
        ..PROCESS_MEMORY_COUNTERS::default()
    };
    // SAFETY: no argument; the pseudo handle of the calling process needs no closing.
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: a live process handle; `counters` is a live structure whose `cb` is its
    // size, as passed.
    if unsafe { K32GetProcessMemoryInfo(process, &mut counters, counters.cb) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(counters.PeakPagefileUsage as u64)
}

/// What macOS states: the physical memory and what is available now, from the counters of
/// the kernel: the free pages, and the pages the system can drop at once, those of files
/// (the page cache) and the purgeable ones. That is the physical memory less what Activity
/// Monitor shows as used (application memory, wired and compressed), and it counts the page
/// cache the system can reclaim once, as Linux's `MemAvailable` does. The speculative
/// pages are file pages and are not in `vm.page_free_count`. `host_statistics64` has the
/// same counts, but after a few calls in a second, of any processes together, the kernel
/// answers it with old ones. macOS has no memory limit of a process to read.
#[cfg(target_os = "macos")]
pub(crate) fn macos_memory() -> io::Result<everygraph_core::SystemMemory> {
    let total = sysctl(c"hw.memsize")?;
    let mut pages = 0;
    for name in [
        c"vm.page_free_count",
        c"vm.page_pageable_external_count",
        c"vm.page_purgeable_count",
    ] {
        pages += sysctl(name)?;
    }
    let page = everygraph_core::widen(crate::pages::page_size());
    let available = pages.saturating_mul(page).min(total);
    Ok(everygraph_core::SystemMemory::new(
        total, available, None, None,
    ))
}

/// A number that the kernel of macOS states by its name, in 4 bytes or in 8: the size of
/// one name changes between versions of macOS.
#[cfg(target_os = "macos")]
fn sysctl(name: &std::ffi::CStr) -> io::Result<u64> {
    let mut value = [0; 8];
    let mut len = value.len();
    // SAFETY: `name` is a C string; `value` is a live array of `len` bytes, which the call
    // writes at most; no new value is set.
    let read = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    let error = io::Error::last_os_error();
    let name = name.to_string_lossy();
    if read != 0 {
        return Err(io::Error::new(error.kind(), format!("{name}: {error}")));
    }
    match (len, value) {
        (4, [a, b, c, d, ..]) => Ok(u64::from(u32::from_ne_bytes([a, b, c, d]))),
        (8, _) => Ok(u64::from_ne_bytes(value)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{name}: {len} bytes, not 4 or 8"),
        )),
    }
}

/// The first revision of a task's virtual-memory counts (`task_vm_info` of
/// `mach/task_info.h`, up to `phys_footprint`: `TASK_VM_INFO_REV0_COUNT`), in bytes.
#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Default)]
struct TaskVmInfo {
    virtual_size: u64,
    region_count: i32,
    page_size: i32,
    resident_size: u64,
    resident_size_peak: u64,
    device: u64,
    device_peak: u64,
    internal: u64,
    internal_peak: u64,
    external: u64,
    external_peak: u64,
    reusable: u64,
    reusable_peak: u64,
    purgeable_volatile_pmap: u64,
    purgeable_volatile_resident: u64,
    purgeable_volatile_virtual: u64,
    compressed: u64,
    compressed_peak: u64,
    compressed_lifetime: u64,
}

// `TASK_VM_INFO_REV0_COUNT`: 36 integers of 4 bytes.
#[cfg(target_os = "macos")]
const _: () = assert!(size_of::<TaskVmInfo>() == 36 * 4);

/// The most resident memory this process has held (`resident_size_peak` of
/// `task_info(TASK_VM_INFO)`), pages of mapped files included.
#[cfg(target_os = "macos")]
pub(crate) fn mach_peak_resident() -> io::Result<u64> {
    /// `TASK_VM_INFO` of `mach/task_info.h`.
    const TASK_VM_INFO: u32 = 22;
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: u32, info: *mut i32, count: *mut u32) -> i32;
    }
    let mut info = TaskVmInfo::default();
    let asked =
        u32::try_from(size_of::<TaskVmInfo>() / size_of::<i32>()).expect("a small structure");
    let mut count = asked;
    // SAFETY: the task port of this process is a static of the C library, set before
    // `main`; `info` is a live structure of `count` integers, which the call fills at
    // most.
    let read = unsafe {
        task_info(
            mach_task_self_,
            TASK_VM_INFO,
            (&raw mut info).cast(),
            &raw mut count,
        )
    };
    if read != 0 {
        return Err(io::Error::other(format!("task_info: Mach error {read}")));
    }
    if count < asked {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("task_info: {count} of {asked} counts"),
        ));
    }
    Ok(info.resident_size_peak)
}

/// Has glibc give back to the system the free memory of its heaps (`malloc_trim(0)`);
/// elsewhere, and under Miri, nothing.
pub(crate) fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu", not(miri)))]
    // SAFETY: no pointer; glibc's own locks guard its arenas.
    unsafe {
        libc::malloc_trim(0);
    }
}
