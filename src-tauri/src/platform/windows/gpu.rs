//! Windows GPU readings: PDH performance counters and D3DKMT (see crate::gpu).

use std::ffi::c_void;

use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA,
};

use crate::gpu::{Adapter, Perf};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct AdapterInfo {
    handle: u32,
    luid_low: u32,
    luid_high: i32,
    sources: u32,
    precise: i32,
}

#[repr(C)]
struct EnumAdapters2 {
    count: u32,
    adapters: *mut AdapterInfo,
}

#[repr(C)]
struct QueryAdapterInfo {
    handle: u32,
    kind: i32,
    data: *mut c_void,
    size: u32,
}

#[repr(C)]
struct CloseAdapter {
    handle: u32,
}

#[repr(C)]
#[derive(Default)]
struct PerfData {
    physical_index: u32,
    memory_frequency: u64,
    max_memory_frequency: u64,
    max_memory_frequency_oc: u64,
    memory_bandwidth: u64,
    pcie_bandwidth: u64,
    fan_rpm: u32,
    power: u32,
    temperature: u32,
    power_state_override: u8,
}

#[repr(C)]
#[derive(Default)]
struct DeviceIds {
    physical_index: u32,
    vendor: u32,
    device: u32,
    sub_vendor: u32,
    sub_system: u32,
    revision: u32,
    bus_type: u32,
}

#[repr(C)]
#[derive(Default)]
struct SegmentSize {
    dedicated_video: u64,
    dedicated_system: u64,
    shared_system: u64,
}

const GETSEGMENTSIZE: i32 = 3;
const ADAPTERADDRESS: i32 = 6;
const ADAPTERREGISTRYINFO: i32 = 8;
const ADAPTERTYPE: i32 = 15;
const PHYSICALADAPTERDEVICEIDS: i32 = 31;
const KMD_DRIVER_VERSION: i32 = 49;
const ADAPTERPERFDATA: i32 = 62;

#[link(name = "gdi32")]
extern "system" {
    fn D3DKMTEnumAdapters2(args: *mut EnumAdapters2) -> i32;
    fn D3DKMTQueryAdapterInfo(args: *mut QueryAdapterInfo) -> i32;
    fn D3DKMTCloseAdapter(args: *const CloseAdapter) -> i32;
}

fn query<T>(handle: u32, kind: i32, out: &mut T) -> bool {
    let mut args = QueryAdapterInfo {
        handle,
        kind,
        data: (out as *mut T).cast(),
        size: std::mem::size_of::<T>() as u32,
    };
    unsafe { D3DKMTQueryAdapterInfo(&mut args) >= 0 }
}

pub fn adapters() -> Vec<Adapter> {
    unsafe {
        let mut args = EnumAdapters2 { count: 0, adapters: std::ptr::null_mut() };
        if D3DKMTEnumAdapters2(&mut args) < 0 || args.count == 0 {
            return Vec::new();
        }
        let mut list = vec![AdapterInfo::default(); args.count as usize];
        args.adapters = list.as_mut_ptr();
        if D3DKMTEnumAdapters2(&mut args) < 0 {
            return Vec::new();
        }
        list.truncate(args.count as usize);
        let mut out = Vec::new();
        for info in list {
            let luid = ((info.luid_high as u32 as u64) << 32) | info.luid_low as u64;
            let mut kind = 0u32;
            query(info.handle, ADAPTERTYPE, &mut kind);
            let render = kind & 1 != 0;
            let software = kind & 4 != 0;
            let mut ids = DeviceIds::default();
            query(info.handle, PHYSICALADAPTERDEVICEIDS, &mut ids);
            // Microsoft Basic Render Driver and other software devices.
            if !render || software || ids.vendor == 0x1414 {
                close_handle(info.handle);
                continue;
            }
            let mut registry = [0u16; 260 * 4];
            let name = if query(info.handle, ADAPTERREGISTRYINFO, &mut registry) {
                let end = registry[..260].iter().position(|&c| c == 0).unwrap_or(260);
                String::from_utf16_lossy(&registry[..end]).trim().to_string()
            } else {
                String::new()
            };
            let mut version = 0u64;
            let driver = query(info.handle, KMD_DRIVER_VERSION, &mut version).then(|| {
                format!("{}.{}.{}.{}", version >> 48, (version >> 32) & 0xFFFF, (version >> 16) & 0xFFFF, version & 0xFFFF)
            });
            let mut address = [0u32; 3];
            let bus = query(info.handle, ADAPTERADDRESS, &mut address).then(|| (address[0], address[1]));
            let mut segments = SegmentSize::default();
            query(info.handle, GETSEGMENTSIZE, &mut segments);
            out.push(Adapter {
                luid,
                name: if name.is_empty() { "GPU".into() } else { name },
                driver,
                vendor: ids.vendor,
                bus,
                dedicated_mb: segments.dedicated_video as f64 / 1_048_576.0,
                handle: info.handle,
            });
        }
        out
    }
}

fn close_handle(handle: u32) {
    unsafe {
        D3DKMTCloseAdapter(&CloseAdapter { handle });
    }
}

pub fn close(adapters: &[Adapter]) {
    for a in adapters {
        close_handle(a.handle);
    }
}

/// Where readings of non-NVIDIA GPUs come from, as Settings shows it.
pub const SOURCE: &str = "Windows";

pub fn perf(adapter: &Adapter) -> Perf {
    let mut data = PerfData::default();
    if !query(adapter.handle, ADAPTERPERFDATA, &mut data) {
        return Perf::default();
    }
    // Drivers that do not fill a field leave it at 0.
    let some = |v: f64| (v > 0.0).then_some(v);
    Perf {
        temp_c: some(data.temperature as f64 / 10.0).filter(|t| *t < 150.0),
        fan_rpm: some(data.fan_rpm as f64),
        mem_clock_mhz: some(data.memory_frequency as f64 / 1e6),
        ..Default::default()
    }
}

pub struct Counters {
    query: *mut c_void,
    engines: *mut c_void,
    memory: *mut c_void,
    shared: *mut c_void,
}

// Only used from the monitor thread.
unsafe impl Send for Counters {}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

impl Counters {
    pub fn open() -> Option<Counters> {
        unsafe {
            let mut query = std::ptr::null_mut();
            if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut engines = std::ptr::null_mut();
            let mut memory = std::ptr::null_mut();
            let mut shared = std::ptr::null_mut();
            let ok = PdhAddEnglishCounterW(query, wide(r"\GPU Engine(*)\Utilization Percentage").as_ptr(), 0, &mut engines) == 0
                && PdhAddEnglishCounterW(query, wide(r"\GPU Adapter Memory(*)\Dedicated Usage").as_ptr(), 0, &mut memory) == 0
                && PdhAddEnglishCounterW(query, wide(r"\GPU Adapter Memory(*)\Shared Usage").as_ptr(), 0, &mut shared) == 0;
            if !ok {
                PdhCloseQuery(query);
                return None;
            }
            Some(Counters { query, engines, memory, shared })
        }
    }

    pub fn collect(&mut self) {
        unsafe {
            PdhCollectQueryData(self.query);
        }
    }

    fn array(&self, counter: *mut c_void) -> Vec<(String, f64)> {
        unsafe {
            let mut size = 0u32;
            let mut count = 0u32;
            let status = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut());
            if status != PDH_MORE_DATA || size == 0 {
                return Vec::new();
            }
            // Item structs followed by their name strings, in one buffer.
            let item = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let mut buffer = vec![0u8; size as usize + item];
            let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 {
                return Vec::new();
            }
            (0..count as usize)
                .filter_map(|i| {
                    let it = &*items.add(i);
                    // 0 = valid, 1 = new data.
                    if it.FmtValue.CStatus > 1 || it.szName.is_null() {
                        return None;
                    }
                    let mut len = 0;
                    while *it.szName.add(len) != 0 {
                        len += 1;
                    }
                    let name = String::from_utf16_lossy(std::slice::from_raw_parts(it.szName, len));
                    Some((name, it.FmtValue.Anonymous.doubleValue))
                })
                .collect()
        }
    }

    pub fn engines(&self) -> Vec<(String, f64)> {
        self.array(self.engines)
    }

    pub fn adapter_memory(&self) -> Vec<(String, f64)> {
        self.array(self.memory)
    }

    pub fn shared_memory(&self) -> Vec<(String, f64)> {
        self.array(self.shared)
    }

    /// Windows' engine counters cover every vendor: nothing to add.
    pub fn device_for_pids(&mut self, _pids: &[u32]) -> Option<u64> {
        None
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}
