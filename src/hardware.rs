//! 硬件监控数据采集：CPU/内存/GPU 使用率及 CPU/GPU/硬盘温度。
//!
//! 数据来源：
//! - CPU 使用率：`GetSystemTimes`
//! - 内存使用率：`GlobalMemoryStatusEx`
//! - GPU 使用率：PDH 计数器 `\GPU Engine(*)\Utilization Percentage`，失败时回退到 `nvidia-smi`
//! - CPU 温度：PDH 计数器 `\Thermal Zone Information(*)\Temperature`（开尔文转摄氏度）
//! - GPU 温度：`nvidia-smi`（无 NVIDIA 显卡时显示 `--`）
//! - 硬盘温度：后台常驻 PowerShell 查询存储可靠性计数器（无权限或不可用时显示 `--`）

use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
    PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery,
    PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;

use crate::UserEvent;
use winit::event_loop::EventLoopProxy;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

/// 一次采样的结果。温度为摄氏度，使用率为 0~100 的百分比；`None` 表示该项不可用。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub disk_temp: Option<f64>,
    pub cpu_temp: Option<f64>,
    pub gpu_temp: Option<f64>,
    pub mem_usage: Option<f64>,
    pub gpu_usage: Option<f64>,
    pub cpu_usage: Option<f64>,
}

/// 每秒采样一次并通过事件循环发送最新快照的后台采样器。
pub struct Sampler {
    stop: Arc<AtomicBool>,
    _disk: DiskTempMonitor,
    thread: Option<JoinHandle<()>>,
}

impl Sampler {
    pub fn start(proxy: EventLoopProxy<UserEvent>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let disk = DiskTempMonitor::start();
        let disk_shared = disk.shared.clone();

        let thread_stop = stop.clone();
        let thread = thread::spawn(move || {
            let mut state = SamplerState::new();
            state.prime();

            // 首次采样前等待一个周期，保证 CPU 与 GPU 占用率有可用的差值
            while !sleep_interruptible(&thread_stop, SAMPLE_INTERVAL) {
                let snapshot = state.sample(&disk_shared);
                if proxy.send_event(UserEvent::Hardware(snapshot)).is_err() {
                    break;
                }
            }
        });

        Self {
            stop,
            _disk: disk,
            thread: Some(thread),
        }
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn sleep_interruptible(stop: &AtomicBool, duration: Duration) -> bool {
    let step = Duration::from_millis(50);
    let mut elapsed = Duration::ZERO;
    while elapsed < duration {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        let remaining = duration - elapsed;
        let chunk = remaining.min(step);
        thread::sleep(chunk);
        elapsed += chunk;
    }
    stop.load(Ordering::Relaxed)
}

// ---------------------------------------------------------------------------
// CPU / 内存
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CpuTimes {
    idle: u64,
    kernel: u64,
    user: u64,
}

fn filetime_to_u64(time: &FILETIME) -> u64 {
    ((time.dwHighDateTime as u64) << 32) | time.dwLowDateTime as u64
}

fn read_cpu_times() -> Option<CpuTimes> {
    let mut idle = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut kernel = idle;
    let mut user = idle;
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }
    Some(CpuTimes {
        idle: filetime_to_u64(&idle),
        kernel: filetime_to_u64(&kernel),
        user: filetime_to_u64(&user),
    })
}

/// CPU 使用率 = (总时间增量 - 空闲时间增量) / 总时间增量。`kernel` 已包含 `idle`。
fn cpu_usage_from_deltas(previous: CpuTimes, current: CpuTimes) -> Option<f64> {
    let idle = current.idle.checked_sub(previous.idle)?;
    let kernel = current.kernel.checked_sub(previous.kernel)?;
    let user = current.user.checked_sub(previous.user)?;
    let total = kernel.checked_add(user)?;
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(idle);
    Some((busy as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
}

fn read_memory_usage() -> Option<f64> {
    unsafe {
        let mut status: MEMORYSTATUSEX = std::mem::zeroed();
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut status) == 0 {
            return None;
        }
        Some(status.dwMemoryLoad as f64)
    }
}

// ---------------------------------------------------------------------------
// PDH 查询（GPU 使用率 / CPU 温度）
// ---------------------------------------------------------------------------

struct PdhQuery {
    handle: PDH_HQUERY,
}

impl PdhQuery {
    fn open() -> Option<Self> {
        let mut handle: PDH_HQUERY = std::ptr::null_mut();
        let status = unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut handle) };
        if status != 0 || handle.is_null() {
            return None;
        }
        Some(Self { handle })
    }

    fn add_english_counter(&self, path: &str) -> Option<PDH_HCOUNTER> {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let mut counter: PDH_HCOUNTER = std::ptr::null_mut();
        let status = unsafe { PdhAddEnglishCounterW(self.handle, wide.as_ptr(), 0, &mut counter) };
        if status != 0 || counter.is_null() {
            return None;
        }
        Some(counter)
    }

    fn collect(&self) {
        unsafe {
            PdhCollectQueryData(self.handle);
        }
    }
}

impl Drop for PdhQuery {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.handle);
        }
    }
}

/// 读取通配符计数器的所有实例值。返回 `None` 表示读取失败。
fn collect_counter_values(counter: PDH_HCOUNTER) -> Option<Vec<(String, f64)>> {
    unsafe {
        let mut size: u32 = 0;
        let mut count: u32 = 0;
        let status = PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut size,
            &mut count,
            std::ptr::null_mut(),
        );
        if status != PDH_MORE_DATA && status != 0 {
            return None;
        }
        if count == 0 || size == 0 {
            return Some(Vec::new());
        }

        // 使用 u64 缓冲区保证指针字段所需的对齐
        let words = (size as usize).div_ceil(std::mem::size_of::<u64>());
        let mut buffer = vec![0u64; words];
        let status = PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut size,
            &mut count,
            buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W,
        );
        if status != 0 {
            return None;
        }

        let items = std::slice::from_raw_parts(
            buffer.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W,
            count as usize,
        );
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            let value_status = item.FmtValue.CStatus;
            if value_status != PDH_CSTATUS_VALID_DATA && value_status != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            let value = item.FmtValue.Anonymous.doubleValue;
            if !value.is_finite() {
                continue;
            }
            let name = if item.szName.is_null() {
                String::new()
            } else {
                read_wide_string(item.szName)
            };
            values.push((name, value));
        }
        Some(values)
    }
}

unsafe fn read_wide_string(ptr: *const u16) -> String {
    unsafe {
        let mut length = 0usize;
        while *ptr.add(length) != 0 {
            length += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, length))
    }
}

/// 从 `GPU Engine` 计数器实例名中提取所属引擎的键，去掉进程号前缀。
/// 例如 `pid_12224_luid_0x0_0x1_phys_0_eng_0_engtype_3d` -> `luid_0x0_0x1_phys_0_eng_0_engtype_3d`。
fn gpu_engine_key(name: &str) -> &str {
    match name.strip_prefix("pid_") {
        Some(rest) => rest.split_once('_').map(|(_, key)| key).unwrap_or(name),
        None => name,
    }
}

/// GPU 使用率：同一引擎上各进程的占用求和，再取所有引擎中的最大值，限制在 0~100。
pub fn aggregate_gpu_usage(samples: &[(String, f64)]) -> Option<f64> {
    let mut engines: Vec<(&str, f64)> = Vec::new();
    for (name, value) in samples {
        if !value.is_finite() || *value < 0.0 {
            continue;
        }
        let key = gpu_engine_key(name);
        match engines.iter_mut().find(|(existing, _)| *existing == key) {
            Some((_, total)) => *total += value,
            None => engines.push((key, *value)),
        }
    }
    engines
        .iter()
        .map(|(_, total)| total.clamp(0.0, 100.0))
        .fold(None, |max: Option<f64>, value| Some(max.map_or(value, |m| m.max(value))))
}

/// 取所有热区中的最高温度（开尔文转摄氏度），过滤明显无效的读数。
pub fn max_celsius_from_kelvin(samples: &[(String, f64)]) -> Option<f64> {
    samples
        .iter()
        .map(|(_, value)| *value)
        .filter(|value| value.is_finite() && (250.0..=450.0).contains(value))
        .map(|value| (value - 273.15).clamp(0.0, 150.0))
        .fold(None, |max: Option<f64>, value| Some(max.map_or(value, |m| m.max(value))))
}

// ---------------------------------------------------------------------------
// nvidia-smi（GPU 温度 / 使用率回退）
// ---------------------------------------------------------------------------

pub fn parse_nvidia_smi(text: &str) -> (Option<f64>, Option<f64>) {
    let mut max_temp: Option<f64> = None;
    let mut max_usage: Option<f64> = None;

    for line in text.lines() {
        let mut parts = line.split(',').map(str::trim);
        if let Some(temp) = parts.next().and_then(|part| part.parse::<f64>().ok())
            && temp.is_finite()
            && (0.0..=150.0).contains(&temp)
        {
            max_temp = Some(max_temp.map_or(temp, |m| m.max(temp)));
        }
        if let Some(usage) = parts.next().and_then(|part| part.parse::<f64>().ok())
            && usage.is_finite()
            && (0.0..=100.0).contains(&usage)
        {
            max_usage = Some(max_usage.map_or(usage, |m| m.max(usage)));
        }
    }

    (max_temp, max_usage)
}

fn query_nvidia_smi() -> (Option<f64>, Option<f64>) {
    let output = Command::new("nvidia-smi")
        .args([
            "--query-gpu=temperature.gpu,utilization.gpu",
            "--format=csv,noheader,nounits",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let Ok(output) = output else {
        return (None, None);
    };
    if !output.status.success() {
        return (None, None);
    }
    parse_nvidia_smi(&String::from_utf8_lossy(&output.stdout))
}

// ---------------------------------------------------------------------------
// 硬盘温度（后台常驻 PowerShell）
// ---------------------------------------------------------------------------

const DISK_TEMP_SCRIPT: &str = r#"
while ($true) {
    try {
        $stats = Get-PhysicalDisk -ErrorAction Stop |
            Get-StorageReliabilityCounter -ErrorAction Stop |
            Where-Object { $_.Temperature -gt 0 -and $_.Temperature -lt 200 } |
            Measure-Object -Property Temperature -Maximum
        if ($stats.Count -gt 0) {
            Write-Output ("disk=" + [int]$stats.Maximum)
        } else {
            Write-Output "disk="
        }
    } catch {
        Write-Output "disk="
    }
    Start-Sleep -Seconds 2
}
"#;

struct DiskTempMonitor {
    shared: Arc<Mutex<Option<f64>>>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    thread: Option<JoinHandle<()>>,
}

impl DiskTempMonitor {
    fn start() -> Self {
        let shared = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let spawned = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", DISK_TEMP_SCRIPT])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();

        let mut child = match spawned {
            Ok(child) => child,
            Err(_) => {
                return Self {
                    shared,
                    stop,
                    child: child_slot,
                    thread: None,
                };
            }
        };

        let stdout = child.stdout.take();
        if let Ok(mut slot) = child_slot.lock() {
            *slot = Some(child);
        }

        let thread_shared = shared.clone();
        let thread_stop = stop.clone();
        let thread = thread::spawn(move || {
            let Some(stdout) = stdout else {
                return;
            };
            for line in BufReader::new(stdout).lines() {
                if thread_stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(line) = line else {
                    break;
                };
                let Some(rest) = line.trim().strip_prefix("disk=") else {
                    continue;
                };
                let value = rest
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite() && (0.0..=150.0).contains(value));
                if let Ok(mut guard) = thread_shared.lock() {
                    *guard = value;
                }
            }
        });

        Self {
            shared,
            stop,
            child: child_slot,
            thread: Some(thread),
        }
    }
}

impl Drop for DiskTempMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut slot) = self.child.lock()
            && let Some(mut child) = slot.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// ---------------------------------------------------------------------------
// 组合采样
// ---------------------------------------------------------------------------

struct SamplerState {
    previous_cpu: Option<CpuTimes>,
    gpu_query: Option<PdhQuery>,
    gpu_counter: Option<PDH_HCOUNTER>,
    thermal_query: Option<PdhQuery>,
    thermal_counter: Option<PDH_HCOUNTER>,
}

impl SamplerState {
    fn new() -> Self {
        let gpu_query = PdhQuery::open();
        let gpu_counter = gpu_query
            .as_ref()
            .and_then(|query| query.add_english_counter(r"\GPU Engine(*)\Utilization Percentage"));
        let thermal_query = PdhQuery::open();
        let thermal_counter = thermal_query
            .as_ref()
            .and_then(|query| query.add_english_counter(r"\Thermal Zone Information(*)\Temperature"));

        Self {
            previous_cpu: None,
            gpu_query,
            gpu_counter,
            thermal_query,
            thermal_counter,
        }
    }

    fn prime(&mut self) {
        self.previous_cpu = read_cpu_times();
        if let Some(query) = &self.gpu_query {
            query.collect();
        }
        if let Some(query) = &self.thermal_query {
            query.collect();
        }
    }

    fn sample(&mut self, disk_shared: &Mutex<Option<f64>>) -> Snapshot {
        let cpu_usage = read_cpu_times().and_then(|current| {
            let usage = self
                .previous_cpu
                .and_then(|previous| cpu_usage_from_deltas(previous, current));
            self.previous_cpu = Some(current);
            usage
        });

        let mem_usage = read_memory_usage();

        let (gpu_temp, nvidia_usage) = query_nvidia_smi();

        let gpu_usage = self.gpu_query.as_ref().and_then(|query| {
            query.collect();
            let counter = self.gpu_counter?;
            let values = collect_counter_values(counter)?;
            aggregate_gpu_usage(&values)
        });
        let gpu_usage = gpu_usage.or(nvidia_usage);

        let cpu_temp = self.thermal_query.as_ref().and_then(|query| {
            query.collect();
            let counter = self.thermal_counter?;
            let values = collect_counter_values(counter)?;
            max_celsius_from_kelvin(&values)
        });

        let disk_temp = disk_shared.lock().ok().and_then(|guard| *guard);

        Snapshot {
            disk_temp,
            cpu_temp,
            gpu_temp,
            mem_usage,
            gpu_usage,
            cpu_usage,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_usage_uses_busy_over_total_delta() {
        let previous = CpuTimes {
            idle: 100,
            kernel: 300,
            user: 100,
        };
        let current = CpuTimes {
            idle: 150,
            kernel: 360,
            user: 120,
        };
        let usage = cpu_usage_from_deltas(previous, current).expect("应有占用率");
        assert!((usage - 37.5).abs() < 1e-9);
    }

    #[test]
    fn cpu_usage_handles_idle_and_zero_delta() {
        let same = CpuTimes {
            idle: 10,
            kernel: 20,
            user: 5,
        };
        assert_eq!(cpu_usage_from_deltas(same, same), None);

        let all_idle = cpu_usage_from_deltas(
            same,
            CpuTimes {
                idle: 30,
                kernel: 40,
                user: 5,
            },
        );
        assert_eq!(all_idle, Some(0.0));
    }

    #[test]
    fn gpu_usage_sums_processes_per_engine_and_takes_max() {
        let samples = vec![
            (
                "pid_100_luid_0x0_0x1_phys_0_eng_0_engtype_3d".to_string(),
                30.0,
            ),
            (
                "pid_200_luid_0x0_0x1_phys_0_eng_0_engtype_3d".to_string(),
                25.0,
            ),
            (
                "pid_100_luid_0x0_0x1_phys_0_eng_1_engtype_copy".to_string(),
                10.0,
            ),
        ];
        let usage = aggregate_gpu_usage(&samples).expect("应有 GPU 使用率");
        assert!((usage - 55.0).abs() < 1e-9);
    }

    #[test]
    fn gpu_usage_is_empty_without_valid_samples() {
        assert_eq!(aggregate_gpu_usage(&[]), None);
        assert_eq!(
            aggregate_gpu_usage(&[("pid_1_x".to_string(), f64::NAN)]),
            None
        );
    }

    #[test]
    fn kelvin_samples_convert_and_pick_hotspot() {
        let samples = vec![
            ("\\_tz.tz00".to_string(), 301.0),
            ("\\_tz.tz01".to_string(), 333.15),
            ("bad".to_string(), 0.0),
        ];
        let temp = max_celsius_from_kelvin(&samples).expect("应得到温度");
        assert!((temp - 60.0).abs() < 1e-9);
    }

    #[test]
    fn nvidia_smi_output_parses_multiple_gpus_and_skips_na() {
        let (temp, usage) = parse_nvidia_smi("50, 12\n61, 40\n[N/A], [N/A]\n");
        assert_eq!(temp, Some(61.0));
        assert_eq!(usage, Some(40.0));
    }

    #[test]
    fn nvidia_smi_missing_output_is_none() {
        assert_eq!(parse_nvidia_smi(""), (None, None));
        assert_eq!(parse_nvidia_smi("[N/A], [N/A]"), (None, None));
    }

    #[test]
    #[ignore = "读取真实硬件数据"]
    fn probe_real_hardware() {
        let mut state = SamplerState::new();
        state.prime();
        let disk = DiskTempMonitor::start();
        thread::sleep(Duration::from_millis(3000));
        println!("first: {:?}", state.sample(&disk.shared));
        thread::sleep(Duration::from_millis(1000));
        println!("second: {:?}", state.sample(&disk.shared));
    }
}
