//! Thin, allocation-conscious wrappers over the Windows APIs the collector needs.
//! Everything here is read-only: nothing opens a process for anything but querying.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfEntry2, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2,
    GetExtendedTcpTable, MIB_TCP_STATE_ESTAB, MIB_TCP_STATE_LISTEN, MIB_TCP_STATE_TIME_WAIT,
    MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::{
    DISK_PERFORMANCE, IOCTL_DISK_PERFORMANCE, IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhOpenQueryW, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W,
    PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};

// ---------------------------------------------------------------- ntdll

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut c_void, len: u32, ret_len: *mut u32) -> i32;
    fn NtQueryInformationProcess(h: HANDLE, class: u32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
}

const SYSTEM_PROCESS_INFORMATION_CLASS: u32 = 5;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

/// x64 layout of SYSTEM_PROCESS_INFORMATION (stable since Windows 7).
#[repr(C)]
struct SystemProcessInformation {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private_size: i64,
    hard_fault_count: u32,
    number_of_threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: UnicodeString,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
    handle_count: u32,
    session_id: u32,
    unique_process_key: usize,
    peak_virtual_size: usize,
    virtual_size: usize,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_page_count: usize,
    read_operation_count: i64,
    write_operation_count: i64,
    other_operation_count: i64,
    read_transfer_count: i64,
    write_transfer_count: i64,
    other_transfer_count: i64,
}

/// Raw, cumulative counters for one process, straight from the kernel.
#[derive(Clone, Debug)]
pub struct ProcRaw {
    pub pid: u32,
    pub ppid: u32,
    /// Where its record is in the snapshot, for `ProcessSnapshotter::name`.
    at: usize,
    pub threads: u32,
    pub handles: u32,
    /// FILETIME (100 ns since 1601) – also the identity that survives pid reuse.
    pub create_time: i64,
    /// user + kernel, 100 ns units.
    pub cpu_time: i64,
    pub working_set: u64,
    /// The part of the working set no other process shares.
    pub working_set_private: u64,
    /// Private commit (what counts against the commit limit).
    pub private_bytes: u64,
    pub hard_faults: u32,
    pub io_read: u64,
    pub io_write: u64,
}

/// One call that returns every process with CPU, memory, handle and I/O counters.
/// This is how Task Manager-class tools stay cheap: no per-process OpenProcess.
pub struct ProcessSnapshotter {
    buf: Vec<u64>,
    /// Threads waiting for a processor at the last snapshot: the "Processor Queue Length"
    /// counter, read from the thread records the kernel returns anyway.
    pub ready_threads: u32,
    /// Everything counted at the last snapshot: (processes, threads, handles).
    pub totals: (u32, u32, u32),
}

/// Each process record is followed by one of these per thread (SYSTEM_THREAD_INFORMATION).
const THREAD_RECORD: usize = 80;
const THREAD_STATE_AT: usize = 68;
const THREAD_READY: u32 = 1;

impl ProcessSnapshotter {
    pub fn new() -> Self {
        Self { buf: vec![0u64; 512 * 1024 / 8], ready_threads: 0, totals: (0, 0, 0) }
    }

    pub fn snapshot(&mut self) -> Vec<ProcRaw> {
        loop {
            let mut needed = 0u32;
            let bytes = (self.buf.len() * 8) as u32;
            let status = unsafe {
                NtQuerySystemInformation(
                    SYSTEM_PROCESS_INFORMATION_CLASS,
                    self.buf.as_mut_ptr() as *mut c_void,
                    bytes,
                    &mut needed,
                )
            };
            if status == STATUS_INFO_LENGTH_MISMATCH {
                let want = (needed as usize).max(bytes as usize) + 64 * 1024;
                self.buf = vec![0u64; want / 8 + 1];
                continue;
            }
            if status < 0 {
                return Vec::new();
            }
            break;
        }

        let mut out = Vec::with_capacity(512);
        let base = self.buf.as_ptr() as *const u8;
        let mut offset = 0usize;
        let mut ready = 0u32;
        let mut totals = (0, 0, 0);
        loop {
            let p = unsafe { &*(base.add(offset) as *const SystemProcessInformation) };
            let pid = p.unique_process_id as u32;
            totals = (totals.0 + 1, totals.1 + p.number_of_threads, totals.2 + p.handle_count);
            if pid != 0 {
                let threads = offset + size_of::<SystemProcessInformation>();
                for i in 0..p.number_of_threads as usize {
                    let state = unsafe { *(base.add(threads + i * THREAD_RECORD + THREAD_STATE_AT) as *const u32) };
                    ready += u32::from(state == THREAD_READY);
                }
                out.push(ProcRaw {
                    pid,
                    ppid: p.inherited_from_unique_process_id as u32,
                    at: offset,
                    threads: p.number_of_threads,
                    handles: p.handle_count,
                    create_time: p.create_time,
                    cpu_time: p.user_time + p.kernel_time,
                    working_set: p.working_set_size as u64,
                    working_set_private: p.working_set_private_size.max(0) as u64,
                    private_bytes: p.pagefile_usage as u64,
                    hard_faults: p.hard_fault_count,
                    io_read: p.read_transfer_count.max(0) as u64,
                    io_write: p.write_transfer_count.max(0) as u64,
                });
            }
            if p.next_entry_offset == 0 {
                break;
            }
            offset += p.next_entry_offset as usize;
        }
        self.ready_threads = ready;
        self.totals = totals;
        out
    }

    /// The image name of a process in the last snapshot. Asked for separately because a
    /// process keeps its name: only new ones need it.
    pub fn name(&self, of: &ProcRaw) -> String {
        let p = unsafe { &*((self.buf.as_ptr() as *const u8).add(of.at) as *const SystemProcessInformation) };
        if p.image_name.buffer.is_null() || p.image_name.length == 0 {
            return if of.pid == 4 { "System".to_string() } else { format!("pid {}", of.pid) };
        }
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p.image_name.buffer, (p.image_name.length / 2) as usize) })
    }
}

// ---------------------------------------------------------------- network

/// Bytes through the physical adapters, asked of each one directly. The performance
/// counters for the same thing cost many times more CPU than the rest of a sample.
#[derive(Default)]
pub struct NetMeter {
    /// (adapter LUID, bytes received, bytes sent) at the last reading.
    rows: Vec<(u64, u64, u64)>,
    listed: Option<std::time::Instant>,
    read: Option<std::time::Instant>,
}

impl NetMeter {
    /// (received, sent) in bytes per second since the previous call.
    pub fn sample(&mut self) -> (f64, f64) {
        let now = std::time::Instant::now();
        // Listing is the slow part, and adapters rarely come and go.
        if self.listed.is_none_or(|t| now.duration_since(t).as_secs() >= 300) {
            let fresh = physical_adapters();
            self.rows = fresh
                .into_iter()
                .map(|f| self.rows.iter().find(|r| r.0 == f.0).copied().unwrap_or(f))
                .collect();
            self.listed = Some(now);
        }
        let dt = self.read.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
        self.read = Some(now);
        let (mut rx, mut tx) = (0u64, 0u64);
        for row in &mut self.rows {
            let mut r: MIB_IF_ROW2 = unsafe { zeroed() };
            r.InterfaceLuid.Value = row.0;
            if unsafe { GetIfEntry2(&mut r) } != 0 {
                continue;
            }
            rx += r.InOctets.saturating_sub(row.1);
            tx += r.OutOctets.saturating_sub(row.2);
            (row.1, row.2) = (r.InOctets, r.OutOctets);
        }
        if dt > 0.0 { (rx as f64 / dt, tx as f64 / dt) } else { (0.0, 0.0) }
    }
}

/// Real network hardware, without the filter layers stacked on it (they repeat its bytes).
fn physical_adapters() -> Vec<(u64, u64, u64)> {
    let mut table: *mut MIB_IF_TABLE2 = null_mut();
    if unsafe { GetIfTable2(&mut table) } != 0 || table.is_null() {
        return Vec::new();
    }
    let rows = unsafe { std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize) };
    let out = rows
        .iter()
        // bit 0: hardware interface, bit 1: filter interface
        .filter(|r| r.InterfaceAndOperStatusFlags._bitfield & 0b11 == 0b01)
        .map(|r| (unsafe { r.InterfaceLuid.Value }, r.InOctets, r.OutOctets))
        .collect();
    unsafe { FreeMibTable(table as *const c_void) };
    out
}

/// Windows' efficiency mode: slower, cooler cores while nobody is waiting on the result.
pub fn set_efficiency(on: bool) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    };
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
    };
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &state as *const _ as *const c_void,
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

// ---------------------------------------------------------------- process details

#[derive(Clone, Debug, Default)]
pub struct ProcDetail {
    pub path: Option<String>,
    pub cmdline: Option<String>,
    pub cwd: Option<String>,
}

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// Full image path, and – when `peb` is true – command line and working directory,
/// read from the target's PEB. Fails quietly for protected or elevated processes.
pub fn proc_detail(pid: u32, peb: bool) -> ProcDetail {
    let mut d = ProcDetail::default();
    let access = if peb { PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ } else { PROCESS_QUERY_LIMITED_INFORMATION };
    let mut h = unsafe { OpenProcess(access, 0, pid) };
    let mut can_read = peb;
    if h.is_null() && peb {
        h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        can_read = false;
    }
    if h.is_null() {
        return d;
    }
    let h = OwnedHandle(h);

    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    if unsafe { QueryFullProcessImageNameW(h.0, 0, buf.as_mut_ptr(), &mut len) } != 0 {
        d.path = Some(String::from_utf16_lossy(&buf[..len as usize]));
    }
    if !can_read {
        return d;
    }

    // PROCESS_BASIC_INFORMATION: PebBaseAddress sits at offset 8 on x64.
    let mut pbi = [0usize; 6];
    let st = unsafe {
        NtQueryInformationProcess(h.0, 0, pbi.as_mut_ptr() as *mut c_void, size_of::<[usize; 6]>() as u32, null_mut())
    };
    if st < 0 || pbi[1] == 0 {
        return d;
    }
    let peb_addr = pbi[1];
    let Some(params) = read_usize(h.0, peb_addr + 0x20) else { return d };
    d.cwd = read_unicode_string(h.0, params + 0x38, 2048).map(|s| s.trim_end_matches('\\').to_string());
    d.cmdline = read_unicode_string(h.0, params + 0x70, 8192);
    d
}

fn read_usize(h: HANDLE, addr: usize) -> Option<usize> {
    let mut v = 0usize;
    let ok = unsafe {
        ReadProcessMemory(h, addr as *const c_void, &mut v as *mut usize as *mut c_void, size_of::<usize>(), null_mut())
    };
    (ok != 0).then_some(v)
}

fn read_unicode_string(h: HANDLE, addr: usize, cap_bytes: usize) -> Option<String> {
    let mut us = [0u8; 16];
    let ok = unsafe { ReadProcessMemory(h, addr as *const c_void, us.as_mut_ptr() as *mut c_void, 16, null_mut()) };
    if ok == 0 {
        return None;
    }
    let len = u16::from_le_bytes([us[0], us[1]]) as usize;
    let ptr = usize::from_le_bytes(us[8..16].try_into().ok()?);
    if len == 0 || ptr == 0 {
        return None;
    }
    let len = len.min(cap_bytes) & !1;
    let mut wide = vec![0u16; len / 2];
    let ok = unsafe { ReadProcessMemory(h, ptr as *const c_void, wide.as_mut_ptr() as *mut c_void, len, null_mut()) };
    (ok != 0).then(|| String::from_utf16_lossy(&wide))
}

// ---------------------------------------------------------------- PDH

const PDH_FMT_NOCAP100: u32 = 0x8000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A PDH query. Counter paths are English, so it works on any display language.
pub struct Pdh {
    q: PDH_HQUERY,
    counters: Vec<(&'static str, PDH_HCOUNTER)>,
    arr: Vec<u64>,
}

unsafe impl Send for Pdh {}

impl Pdh {
    pub fn new() -> Option<Self> {
        let mut q: PDH_HQUERY = null_mut();
        let st = unsafe { PdhOpenQueryW(null(), 0, &mut q) };
        (st == 0).then(|| Self { q, counters: Vec::new(), arr: vec![0u64; 4096] })
    }

    pub fn add(&mut self, key: &'static str, path: &str) -> bool {
        let mut c: PDH_HCOUNTER = null_mut();
        let w = wide(path);
        let st = unsafe { PdhAddEnglishCounterW(self.q, w.as_ptr(), 0, &mut c) };
        if st == 0 {
            self.counters.push((key, c));
            true
        } else {
            false
        }
    }

    pub fn collect(&self) {
        unsafe { PdhCollectQueryData(self.q) };
    }

    fn handle(&self, key: &str) -> Option<PDH_HCOUNTER> {
        self.counters.iter().find(|(k, _)| *k == key).map(|(_, c)| *c)
    }

    pub fn value(&self, key: &str) -> Option<f64> {
        let c = self.handle(key)?;
        let mut v: PDH_FMT_COUNTERVALUE = unsafe { zeroed() };
        let st = unsafe { PdhGetFormattedCounterValue(c, PDH_FMT_DOUBLE | PDH_FMT_NOCAP100, null_mut(), &mut v) };
        if st != 0 || v.CStatus > 1 {
            return None;
        }
        Some(unsafe { v.Anonymous.doubleValue })
    }

    /// Every instance of a wildcard counter, as (instance name, value).
    pub fn array(&mut self, key: &str) -> Vec<(String, f64)> {
        self.array_above(key, f64::MIN)
    }

    /// The same, leaving out values up to `floor`: most engines of a GPU are idle.
    pub fn array_above(&mut self, key: &str, floor: f64) -> Vec<(String, f64)> {
        let Some(c) = self.handle(key) else { return Vec::new() };
        let mut out = Vec::new();
        for _ in 0..3 {
            let mut size = (self.arr.len() * 8) as u32;
            let mut count = 0u32;
            let st = unsafe {
                PdhGetFormattedCounterArrayW(
                    c,
                    PDH_FMT_DOUBLE | PDH_FMT_NOCAP100,
                    &mut size,
                    &mut count,
                    self.arr.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W,
                )
            };
            if st == PDH_MORE_DATA {
                self.arr = vec![0u64; size as usize / 8 + 64];
                continue;
            }
            if st != 0 {
                return out;
            }
            let items = unsafe {
                std::slice::from_raw_parts(self.arr.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W, count as usize)
            };
            for it in items {
                let value = unsafe { it.FmtValue.Anonymous.doubleValue };
                if it.FmtValue.CStatus > 1 || it.szName.is_null() || value <= floor {
                    continue;
                }
                out.push((unsafe { wide_ptr_to_string(it.szName) }, value));
            }
            return out;
        }
        out
    }
}

unsafe fn wide_ptr_to_string(p: *const u16) -> String {
    let mut n = 0usize;
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

// ---------------------------------------------------------------- TCP

#[derive(Clone, Debug, Default)]
pub struct PidNet {
    pub established: u32,
    pub other: u32,
    pub listen: Vec<u16>,
}

#[derive(Clone, Debug, Default)]
pub struct TcpSummary {
    pub per_pid: HashMap<u32, PidNet>,
    pub established: u32,
    pub time_wait: u32,
    pub listening: u32,
    pub total: u32,
}

/// `buf` is kept between calls: asking Windows how much room it needs costs as much as the
/// answer itself.
pub fn tcp_summary(buf: &mut Vec<u32>) -> TcpSummary {
    let mut s = TcpSummary::default();
    for af in [2u32, 23u32] {
        let mut filled = false;
        for _ in 0..3 {
            let mut size = (buf.len() * 4) as u32;
            match unsafe { GetExtendedTcpTable(buf.as_mut_ptr() as *mut c_void, &mut size, 0, af, TCP_TABLE_OWNER_PID_ALL, 0) } {
                0 => filled = true,
                ERROR_INSUFFICIENT_BUFFER => {
                    buf.resize(size as usize / 4 + 1024, 0);
                    continue;
                }
                _ => {}
            }
            break;
        }
        if !filled || buf.is_empty() {
            continue;
        }
        let n = buf[0] as usize;
        let rows = unsafe { (buf.as_ptr() as *const u8).add(4) };
        for i in 0..n {
            let (state, port, pid) = if af == 2 {
                let r = unsafe { &*(rows as *const MIB_TCPROW_OWNER_PID).add(i) };
                (r.dwState as i32, r.dwLocalPort, r.dwOwningPid)
            } else {
                let r = unsafe { &*(rows as *const MIB_TCP6ROW_OWNER_PID).add(i) };
                (r.dwState as i32, r.dwLocalPort, r.dwOwningPid)
            };
            s.total += 1;
            let port = u16::from_be((port & 0xFFFF) as u16);
            let state = state as u32;
            if state == MIB_TCP_STATE_TIME_WAIT as u32 {
                s.time_wait += 1;
                continue;
            }
            let e = s.per_pid.entry(pid).or_default();
            if state == MIB_TCP_STATE_LISTEN as u32 {
                s.listening += 1;
                if !e.listen.contains(&port) {
                    e.listen.push(port);
                }
            } else if state == MIB_TCP_STATE_ESTAB as u32 {
                s.established += 1;
                e.established += 1;
            } else {
                e.other += 1;
            }
        }
    }
    for v in s.per_pid.values_mut() {
        v.listen.sort_unstable();
    }
    s
}

// ---------------------------------------------------------------- memory, power, volumes

/// The memory figures that change, straight from the kernel: the numbers of Task Manager and of
/// the "Memory" performance counters, for a thirtieth of what either costs to ask.
#[derive(Clone, Copy, Debug, Default)]
pub struct MemoryNow {
    pub avail: u64,
    pub commit: u64,
    pub commit_limit: u64,
    pub commit_peak: u64,
    pub kernel_paged: u64,
    pub kernel_nonpaged: u64,
    /// Since the start: times something was read back from disk, and how many pages.
    pub page_reads: u32,
    pub pages_in: u32,
}

pub fn memory_now() -> Option<MemoryNow> {
    const SYSTEM_PERFORMANCE_INFORMATION_CLASS: u32 = 2;
    // Counts of 4 KB pages after a few 64-bit transfer totals (stable since Windows 2000;
    // newer versions only add to the end).
    let mut b = [0u64; 64];
    let mut n = 0u32;
    let status = unsafe { NtQuerySystemInformation(SYSTEM_PERFORMANCE_INFORMATION_CLASS, b.as_mut_ptr() as *mut c_void, size_of_val(&b) as u32, &mut n) };
    if status < 0 {
        return None;
    }
    let word = |i: usize| (b[i / 2] >> (i % 2 * 32)) as u32;
    let pages = |i: usize| word(i) as u64 * 4096;
    Some(MemoryNow {
        avail: pages(11),
        commit: pages(12),
        commit_limit: pages(13),
        commit_peak: pages(14),
        pages_in: word(20),
        page_reads: word(21),
        kernel_paged: pages(28),
        kernel_nonpaged: pages(29),
    })
}

/// (RAM installed, RAM used as file cache). Slower than the rest, and hardly ever changes.
pub fn ram_and_cache() -> (u64, u64) {
    let mut p: PERFORMANCE_INFORMATION = unsafe { zeroed() };
    p.cb = size_of::<PERFORMANCE_INFORMATION>() as u32;
    unsafe { GetPerformanceInfo(&mut p, p.cb) };
    (p.PhysicalTotal as u64 * p.PageSize as u64, p.SystemCache as u64 * p.PageSize as u64)
}

/// A drive or volume opened only to ask about it, which needs no rights.
fn device(name: &str) -> Option<OwnedHandle> {
    let h = unsafe { CreateFileW(wide(&format!(r"\\.\{name}")).as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
    (h != INVALID_HANDLE_VALUE).then(|| OwnedHandle(h))
}

/// Asks a device for one of its fixed-size records.
fn ask<T: Default>(name: &str, code: u32) -> Option<T> {
    let h = device(name)?;
    let (mut out, mut n) = (T::default(), 0u32);
    let ok = unsafe { DeviceIoControl(h.0, code, null(), 0, &mut out as *mut T as *mut c_void, size_of::<T>() as u32, &mut n, null_mut()) };
    (ok != 0).then_some(out)
}

pub struct DiskRates {
    /// Its drive letters ("C:", "D: E:"), or "Disk 1" without any.
    pub name: String,
    pub active: f64,
    pub latency_ms: f64,
    pub queue: f64,
    pub read_bps: f64,
    pub write_bps: f64,
}

/// What each physical disk did since the last reading, from the disks' own counters: the
/// source of the "PhysicalDisk" performance counters, without the machinery around them.
/// Nothing stays open in between, so a drive can always be unplugged.
#[derive(Default)]
pub struct DiskMeter {
    drives: Vec<(u32, String, Option<DISK_PERFORMANCE>)>,
    listed: Option<std::time::Instant>,
}

impl DiskMeter {
    pub fn sample(&mut self) -> Vec<DiskRates> {
        if self.listed.is_none_or(|t| t.elapsed().as_secs() >= 30) {
            self.listed = Some(std::time::Instant::now());
            let mut before = std::mem::take(&mut self.drives);
            self.drives = drive_names()
                .into_iter()
                .map(|(i, name)| {
                    let last = before.iter_mut().find(|d| d.0 == i).and_then(|d| d.2.take());
                    (i, name, last)
                })
                .collect();
        }
        let mut out = Vec::with_capacity(self.drives.len());
        for (i, name, last) in &mut self.drives {
            let Some(now) = ask::<DISK_PERFORMANCE>(&format!("PhysicalDrive{i}"), IOCTL_DISK_PERFORMANCE) else {
                *last = None;
                continue;
            };
            let was = last.replace(now).unwrap_or(now);
            // everything the disk times is in 100 ns
            let time = (now.QueryTime - was.QueryTime) as f64;
            let part = |a: i64, b: i64| if time > 0.0 { (a - b).max(0) as f64 / time } else { 0.0 };
            let transfers = now.ReadCount.wrapping_sub(was.ReadCount) as f64 + now.WriteCount.wrapping_sub(was.WriteCount) as f64;
            let spent = (now.ReadTime - was.ReadTime + now.WriteTime - was.WriteTime).max(0) as f64;
            out.push(DiskRates {
                name: name.clone(),
                active: if time > 0.0 { (100.0 - part(now.IdleTime, was.IdleTime) * 100.0).clamp(0.0, 100.0) } else { 0.0 },
                latency_ms: if transfers > 0.0 { spent / transfers / 1e4 } else { 0.0 },
                queue: now.QueueDepth as f64,
                read_bps: part(now.BytesRead, was.BytesRead) * 1e7,
                write_bps: part(now.BytesWritten, was.BytesWritten) * 1e7,
            });
        }
        out
    }
}

/// Every physical disk by number, with the letters of the volumes on it.
fn drive_names() -> Vec<(u32, String)> {
    let mut drives: Vec<(u32, String)> =
        (0..16u32).filter(|i| device(&format!("PhysicalDrive{i}")).is_some()).map(|i| (i, String::new())).collect();
    let mask = unsafe { GetLogicalDrives() };
    for letter in (0..26u32).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i as u8) as char) {
        // removable and fixed drives only
        if !matches!(unsafe { GetDriveTypeW(wide(&format!("{letter}:\\")).as_ptr()) }, 2 | 3) {
            continue;
        }
        let Some(at) = ask::<STORAGE_DEVICE_NUMBER>(&format!("{letter}:"), IOCTL_STORAGE_GET_DEVICE_NUMBER) else { continue };
        const FILE_DEVICE_DISK: u32 = 7;
        if let Some((_, name)) = drives.iter_mut().find(|d| at.DeviceType == FILE_DEVICE_DISK && d.0 == at.DeviceNumber) {
            if !name.is_empty() {
                name.push(' ');
            }
            name.push(letter);
            name.push(':');
        }
    }
    for (i, name) in drives.iter_mut().filter(|d| d.1.is_empty()) {
        *name = format!("Disk {i}");
    }
    drives
}

/// (on AC power, battery percent if a battery exists)
pub fn power() -> (bool, Option<u8>) {
    let mut s: SYSTEM_POWER_STATUS = unsafe { zeroed() };
    if unsafe { GetSystemPowerStatus(&mut s) } == 0 {
        return (true, None);
    }
    let battery = (s.BatteryFlag != 128 && s.BatteryFlag != 255 && s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent);
    (s.ACLineStatus != 0, battery)
}

/// (watts in or out of the battery, seconds left on it), as far as it reports them.
pub fn battery_flow() -> (Option<f64>, Option<u64>) {
    use windows_sys::Win32::System::Power::{CallNtPowerInformation, SystemBatteryState, SYSTEM_BATTERY_STATE};
    let mut b = SYSTEM_BATTERY_STATE::default();
    let rc = unsafe { CallNtPowerInformation(SystemBatteryState, std::ptr::null(), 0, &mut b as *mut _ as *mut _, size_of::<SYSTEM_BATTERY_STATE>() as u32) };
    if rc != 0 || b.BatteryPresent == 0 {
        return (None, None);
    }
    // milliwatts, negative while it drains
    let rate = b.Rate as i32;
    let watts = (rate != i32::MIN).then(|| rate.unsigned_abs() as f64 / 1000.0).filter(|w| *w < 1000.0);
    let left = (b.Discharging != 0 && b.EstimatedTime != u32::MAX).then_some(b.EstimatedTime as u64);
    (watts, left)
}

/// The hottest drive that reports a temperature. Needs no rights: the drive is only asked, not opened to read.
pub fn drive_temp() -> Option<f64> {
    use windows_sys::Win32::System::Ioctl::{StorageDeviceTemperatureProperty, IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_PROPERTY_QUERY, STORAGE_TEMPERATURE_DATA_DESCRIPTOR};
    let one = |i: u32| unsafe {
        let drive = device(&format!("PhysicalDrive{i}"))?;
        let query = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceTemperatureProperty, ..Default::default() };
        // room for several sensors after the first
        let mut out = [0u64; 64];
        let mut n = 0u32;
        let ok = DeviceIoControl(drive.0, IOCTL_STORAGE_QUERY_PROPERTY, &query as *const _ as *const _, size_of::<STORAGE_PROPERTY_QUERY>() as u32, out.as_mut_ptr() as *mut _, size_of_val(&out) as u32, &mut n, null_mut());
        let d = &*(out.as_ptr() as *const STORAGE_TEMPERATURE_DATA_DESCRIPTOR);
        (ok != 0 && n as usize >= size_of::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>() && d.InfoCount > 0).then_some(d.TemperatureInfo[0].Temperature as f64)
    };
    (0..4).filter_map(one).filter(|c| (1.0..150.0).contains(c)).reduce(f64::max)
}

/// Fixed volumes as (mount, free bytes, total bytes).
pub fn volumes() -> Vec<(String, u64, u64)> {
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let root = format!("{}:\\", (b'A' + i as u8) as char);
        let w = wide(&root);
        if unsafe { GetDriveTypeW(w.as_ptr()) } != 3 {
            continue; // DRIVE_FIXED only
        }
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        if unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) } != 0 && total > 0 {
            out.push((root[..2].to_string(), avail, total));
        }
    }
    out
}

/// Hands resident pages back to Windows. Called while nobody is watching, so the
/// service's working set reflects what it uses, not what it touched at startup.
pub fn trim_working_set() {
    unsafe {
        windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet(
            windows_sys::Win32::System::Threading::GetCurrentProcess(),
        );
    }
}

/// Processor time so far, idle and in all, over all cores.
pub fn processor_times() -> Option<(u64, u64)> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetSystemTimes;
    let (mut idle, mut kernel, mut user): (FILETIME, FILETIME, FILETIME) = unsafe { zeroed() };
    let n = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    // the kernel's time includes the idle time
    (unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0).then(|| (n(idle), n(kernel) + n(user)))
}

pub fn uptime_secs() -> u64 {
    unsafe { GetTickCount64() / 1000 }
}

pub fn filetime_to_unix(ft: i64) -> u64 {
    // 100 ns intervals since 1601-01-01 -> seconds since 1970-01-01
    ((ft / 10_000_000) - 11_644_473_600).max(0) as u64
}

// ---------------------------------------------------------------- hardware

/// The processor's base clock in MHz.
pub fn base_mhz() -> f64 {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
    let (key, val) = (wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"), wide("~MHz"));
    let (mut mhz, mut size) = (0u32, 4u32);
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), val.as_ptr(), RRF_RT_REG_DWORD, null_mut(), &mut mhz as *mut u32 as *mut _, &mut size) };
    mhz as f64
}

/// Memory on the largest graphics card; 0 when graphics are part of the processor.
pub fn card_memory() -> u64 {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_QWORD};
    let val = wide("HardwareInformation.qwMemorySize");
    let one = |i: u32| {
        let key = wide(&format!(r"SYSTEM\CurrentControlSet\Control\Class\{{4d36e968-e325-11ce-bfc1-08002be10318}}\{i:04}"));
        let (mut bytes, mut size) = (0u64, 8u32);
        let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), val.as_ptr(), RRF_RT_REG_QWORD, null_mut(), &mut bytes as *mut u64 as *mut _, &mut size) };
        if rc == 0 { bytes } else { 0 }
    };
    // Built-in graphics may report a sliver of their own; a real card has far more.
    (0..10).map(one).max().filter(|b| *b >= 1 << 30).unwrap_or(0)
}

// ---------------------------------------------------------------- autostart

/// Whether Sentio has a per-user Run entry.
pub fn autostart_enabled() -> bool {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let val = wide("Sentio");
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), null_mut()) };
    rc == 0
}

// ---------------------------------------------------------------- Credential Manager

/// Reads a generic credential's secret (stored as UTF-8) for the signed-in user.
pub fn cred_read(target: &str) -> Option<String> {
    use windows_sys::Win32::Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC};
    let t = wide(target);
    let mut p: *mut CREDENTIALW = null_mut();
    if unsafe { CredReadW(t.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) } == 0 || p.is_null() {
        return None;
    }
    let c = unsafe { &*p };
    let bytes = unsafe { std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize) }.to_vec();
    unsafe { CredFree(p as *const c_void) };
    String::from_utf8(bytes).ok()
}

/// Saves a generic credential, encrypted by Windows for this user on this machine.
pub fn cred_write(target: &str, user: &str, secret: &str) -> bool {
    use windows_sys::Win32::Security::Credentials::{CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC};
    let mut t = wide(target);
    let mut u = wide(user);
    let mut blob = secret.as_bytes().to_vec();
    let mut c: CREDENTIALW = unsafe { zeroed() };
    c.Type = CRED_TYPE_GENERIC;
    c.TargetName = t.as_mut_ptr();
    c.UserName = u.as_mut_ptr();
    c.CredentialBlobSize = blob.len() as u32;
    c.CredentialBlob = blob.as_mut_ptr();
    c.Persist = CRED_PERSIST_LOCAL_MACHINE;
    unsafe { CredWriteW(&c, 0) != 0 }
}

pub fn cred_delete(target: &str) {
    use windows_sys::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};
    let t = wide(target);
    unsafe { CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The thread records are read by offset; each must name the process it follows.
    #[test]
    fn thread_records_line_up() {
        let mut s = ProcessSnapshotter::new();
        let procs = s.snapshot();
        let base = s.buf.as_ptr() as *const u8;
        let mut offset = 0usize;
        loop {
            let p = unsafe { &*(base.add(offset) as *const SystemProcessInformation) };
            for i in 0..p.number_of_threads as usize {
                let at = offset + size_of::<SystemProcessInformation>() + i * THREAD_RECORD;
                // CLIENT_ID.UniqueProcess
                let owner = unsafe { *(base.add(at + 40) as *const usize) };
                let state = unsafe { *(base.add(at + THREAD_STATE_AT) as *const u32) };
                assert_eq!(owner, p.unique_process_id);
                assert!(state <= 9, "state {state}");
            }
            if p.next_entry_offset == 0 {
                break;
            }
            offset += p.next_entry_offset as usize;
        }
        assert!(!procs.is_empty());
        assert!(s.ready_threads < procs.iter().map(|p| p.threads).sum());
    }
}
