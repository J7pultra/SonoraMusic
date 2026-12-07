use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareProfile {
    pub recommended_mode: String, // "normal" | "light"
    pub score: i32,               // 0..=100
    pub cpu_name: String,
    pub physical_cores: usize,
    pub logical_threads: usize,
    pub cpu_generation: Option<u32>,
    pub cpu_tier: String, // "high" | "mid" | "low" | "legacy"
    pub has_avx2: bool,
    pub gpu_name: String,
    pub gpu_vram_mb: u64,
    pub gpu_tier: String, // "dedicated" | "modern_igpu" | "legacy_igpu" | "software"
    pub total_ram_gb: f32,
    pub is_software_renderer: bool,
    pub trigger_reasons: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RawHardwareProbe {
    pub cpu_name: String,
    pub physical_cores: usize,
    pub logical_threads: usize,
    pub has_avx2: bool,
    pub gpu_name: String,
    pub gpu_vendor_id: u32,
    pub gpu_vram_mb: u64,
    pub is_software_adapter: bool,
    pub total_ram_gb: f32,
}

pub fn detect_hardware_profile() -> HardwareProfile {
    let raw = probe_native_hardware();
    evaluate_hardware_profile(&raw)
}

pub fn parse_cpu_tier(
    cpu_name: &str,
    physical_cores: usize,
    has_avx2: bool,
) -> (Option<u32>, &'static str) {
    let lower = cpu_name.to_ascii_lowercase();

    // 1. Intel Core Ultra / Core Series 1 & 2 (e.g. "Core Ultra 7 155H", "Core 5 120U")
    if lower.contains("core(tm) ultra") || lower.contains("core ultra") {
        return (Some(14), "high");
    }
    static RE_CORE_SERIES: OnceLock<Regex> = OnceLock::new();
    let re_core_series = RE_CORE_SERIES
        .get_or_init(|| Regex::new(r"(?i)core(?:\(tm\))?\s+[3579]\s+([12]\d{2}[a-z]*)").unwrap());
    if let Some(caps) = re_core_series.captures(cpu_name) {
        let model = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let gen = model.chars().next().and_then(|c| c.to_digit(10)).map(|d| 13 + d);
        return (gen, "high");
    }

    // 2. Classic Intel Core i3/i5/i7/i9 / m3-m7 (e.g. i5-13450HX, i5-5200U, i3-1005G1)
    static RE_INTEL_CORE: OnceLock<Regex> = OnceLock::new();
    let re_intel_core = RE_INTEL_CORE.get_or_init(|| {
        Regex::new(r"(?i)(?:i[3579]|m[357])-(\d{3,5})([a-z0-9]*)").unwrap()
    });
    if let Some(caps) = re_intel_core.captures(cpu_name) {
        let num_str = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let suffix = caps
            .get(2)
            .map(|m| m.as_str().to_ascii_uppercase())
            .unwrap_or_default();
        let is_m_series = caps
            .get(0)
            .map(|m| m.as_str().to_ascii_lowercase().starts_with('m'))
            .unwrap_or(false);

        let gen = match num_str.len() {
            5 => num_str[..2].parse::<u32>().ok(),
            4 => {
                let first2 = num_str[..2].parse::<u32>().ok();
                if matches!(first2, Some(10..=14)) {
                    first2
                } else {
                    num_str[..1].parse::<u32>().ok()
                }
            }
            3 => Some(1),
            _ => None,
        };

        if let Some(g) = gen {
            if g <= 3 {
                return (Some(g), "legacy");
            }
            if is_m_series || suffix.contains('Y') {
                return (Some(g), "legacy");
            }
            let is_perf_suffix = suffix.starts_with("HX")
                || suffix.starts_with("HK")
                || suffix.starts_with('H')
                || suffix.starts_with('K')
                || suffix == "F"
                || suffix.is_empty();

            if g >= 10 && is_perf_suffix {
                return (Some(g), "high");
            }
            if g >= 12 && (suffix.starts_with('P') || suffix.starts_with('U')) && physical_cores >= 6 {
                return (Some(g), "high");
            }
            if (g <= 7 && (suffix.starts_with('U') || suffix.starts_with('M'))) || physical_cores <= 2 {
                return (Some(g), "low");
            }
            if (8..=11).contains(&g) && physical_cores >= 4 {
                return (Some(g), "mid");
            }
            if (4..=7).contains(&g) && physical_cores >= 4 {
                return (Some(g), "mid");
            }
            return (Some(g), "low");
        }
    }

    // 3. Intel Entry: N95/N97/N100/N200/N305 vs Celeron / Pentium / Atom
    static RE_INTEL_N: OnceLock<Regex> = OnceLock::new();
    let re_intel_n = RE_INTEL_N.get_or_init(|| Regex::new(r"(?i)\bN(95|97|100|200|305)\b").unwrap());
    if re_intel_n.is_match(cpu_name) && physical_cores >= 4 && has_avx2 {
        return (Some(12), "low");
    }
    if lower.contains("celeron") || lower.contains("pentium") || lower.contains("atom") {
        return (None, "legacy");
    }

    // 4. AMD Ryzen / Ryzen AI
    if lower.contains("ryzen ai") {
        return (Some(8), "high");
    }
    static RE_RYZEN: OnceLock<Regex> = OnceLock::new();
    let re_ryzen = RE_RYZEN.get_or_init(|| {
        Regex::new(r"(?i)ryzen\s+(?:[3579]\s+)?(\d{4})([a-z0-9]*)").unwrap()
    });
    if let Some(caps) = re_ryzen.captures(cpu_name) {
        let num_str = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let suffix = caps
            .get(2)
            .map(|m| m.as_str().to_ascii_uppercase())
            .unwrap_or_default();
        if let Ok(model) = num_str.parse::<u32>() {
            let series = model / 1000;
            let third_digit = (model / 100) % 10;
            let arch_digit = (model / 10) % 10;

            if physical_cores <= 2 {
                return (Some(series), "low");
            }
            // Ryzen 7x20U (e.g. 7320U, 7520U) are Zen 2 entry chips
            if series == 7 && arch_digit == 2 && physical_cores <= 4 {
                return (Some(series), "low");
            }
            if series >= 5 {
                if suffix.starts_with('U') && physical_cores <= 4 && third_digit <= 5 {
                    return (Some(series), "mid");
                }
                return (Some(series), "high");
            }
            if (3..=4).contains(&series) {
                if (suffix.starts_with('H') || suffix.starts_with('X')) && physical_cores >= 6 {
                    return (Some(series), "high");
                }
                return (Some(series), "mid");
            }
            if physical_cores >= 4 {
                return (Some(series), "mid");
            }
            return (Some(series), "low");
        }
    }

    // 5. AMD Legacy (Athlon, A-Series, E-Series, FX, Sempron)
    if lower.contains("athlon") {
        if has_avx2 && physical_cores >= 4 {
            return (None, "low");
        }
        return (None, "legacy");
    }
    if lower.contains("fx-")
        || lower.contains("sempron")
        || Regex::new(r"(?i)\b(a4|a6|a8|a10|a12|e1|e2)-")
            .unwrap()
            .is_match(cpu_name)
    {
        return (None, "legacy");
    }

    // 6. ARM / Snapdragon X
    if lower.contains("snapdragon(r) x") || lower.contains("snapdragon x") {
        return (None, "high");
    }

    // Fallback by cores + AVX2
    if physical_cores >= 8 && has_avx2 {
        (None, "high")
    } else if physical_cores >= 4 && has_avx2 {
        (None, "mid")
    } else if physical_cores >= 4 || has_avx2 {
        (None, "low")
    } else {
        (None, "legacy")
    }
}

pub fn classify_gpu(
    gpu_name: &str,
    vendor_id: u32,
    gpu_vram_mb: u64,
    is_software_adapter: bool,
    cpu_name: &str,
    cpu_generation: Option<u32>,
) -> &'static str {
    let lower = gpu_name.to_ascii_lowercase();
    let cpu_lower = cpu_name.to_ascii_lowercase();

    if is_software_adapter
        || lower.contains("basic render")
        || lower.contains("swiftshader")
        || lower.contains("llvmpipe")
    {
        return "software";
    }

    // Legacy discrete low-VRAM GPUs (GT 210/610/710/730, Radeon HD 5450...)
    let is_known_legacy_discrete = lower.contains("gt 210")
        || lower.contains("gt 610")
        || lower.contains("gt 710")
        || lower.contains("gt 730")
        || lower.contains("hd 5450")
        || lower.contains("hd 4");
    if is_known_legacy_discrete || (gpu_vram_mb > 0 && gpu_vram_mb < 1500 && vendor_id == 0x10DE) {
        return "legacy_igpu";
    }

    let is_dedicated_vendor = vendor_id == 0x10DE
        || (vendor_id == 0x1002 && gpu_vram_mb >= 1800)
        || (vendor_id == 0x8086 && lower.contains("arc") && gpu_vram_mb >= 1800);
    let is_dedicated_name = lower.contains("rtx")
        || lower.contains("gtx")
        || lower.contains("quadro")
        || lower.contains("radeon rx")
        || lower.contains("radeon pro")
        || (lower.contains("arc") && gpu_vram_mb >= 1800);

    if gpu_vram_mb >= 1800 && (is_dedicated_vendor || is_dedicated_name) {
        return "dedicated";
    }

    // Modern iGPUs
    if lower.contains("iris")
        || (lower.contains("arc") && lower.contains("graphics"))
        || lower.contains("radeon 660m")
        || lower.contains("radeon 680m")
        || lower.contains("radeon 740m")
        || lower.contains("radeon 760m")
        || lower.contains("radeon 780m")
        || lower.contains("radeon 880m")
        || lower.contains("radeon 890m")
        || lower.contains("vega")
    {
        return "modern_igpu";
    }

    if lower.contains("uhd graphics")
        && (cpu_generation.is_some_and(|g| g >= 11) || cpu_lower.contains("core ultra"))
    {
        return "modern_igpu";
    }

    if (lower.contains("radeon(tm) graphics") || lower.contains("amd radeon graphics"))
        && cpu_lower.contains("ryzen")
        && cpu_generation.is_some_and(|g| g >= 4)
    {
        return "modern_igpu";
    }

    if lower.contains("hd graphics")
        || lower.contains("uhd graphics")
        || lower.contains("gma")
        || lower.contains("radeon r2")
        || lower.contains("radeon r3")
        || lower.contains("radeon r4")
        || lower.contains("radeon r5")
        || lower.contains("radeon r7")
        || gpu_vram_mb < 512
    {
        return "legacy_igpu";
    }

    "modern_igpu"
}

pub fn evaluate_hardware_profile(raw: &RawHardwareProbe) -> HardwareProfile {
    let (cpu_generation, cpu_tier) =
        parse_cpu_tier(&raw.cpu_name, raw.physical_cores, raw.has_avx2);
    let gpu_tier = classify_gpu(
        &raw.gpu_name,
        raw.gpu_vendor_id,
        raw.gpu_vram_mb,
        raw.is_software_adapter,
        &raw.cpu_name,
        cpu_generation,
    );
    let is_software_renderer = gpu_tier == "software";

    let mut trigger_reasons = Vec::new();
    if raw.total_ram_gb <= 4.5 {
        trigger_reasons.push(format!("Memoria RAM limitada ({:.1} GB)", raw.total_ram_gb));
    }
    if is_software_renderer {
        trigger_reasons.push("Renderizador gráfico por software sin aceleración GPU".to_string());
    }
    if raw.physical_cores <= 2 && gpu_tier != "dedicated" {
        trigger_reasons.push(format!(
            "Procesador de {} núcleos físicos sin GPU dedicada",
            raw.physical_cores
        ));
    }
    if !raw.has_avx2 && gpu_tier != "dedicated" {
        trigger_reasons.push("Arquitectura de CPU antigua sin soporte AVX2".to_string());
    }

    let gpu_pts: i32 = match gpu_tier {
        "dedicated" => 40,
        "modern_igpu" => 30,
        "legacy_igpu" => 10,
        _ => 0,
    };

    let mut cpu_pts: i32 = match cpu_tier {
        "high" => 40,
        "mid" => 28,
        "low" => 14,
        _ => 5,
    };
    if raw.physical_cores <= 2 {
        cpu_pts = (cpu_pts - 8).max(0);
    } else if raw.physical_cores >= 6 {
        cpu_pts = (cpu_pts + 5).min(40);
    }

    let ram_pts: i32 = if raw.total_ram_gb >= 15.0 {
        20
    } else if raw.total_ram_gb >= 11.0 {
        16
    } else if raw.total_ram_gb >= 7.0 {
        11
    } else {
        4
    };

    let score = (gpu_pts + cpu_pts + ram_pts).clamp(0, 100);
    let recommended_mode = if !trigger_reasons.is_empty() || score < 52 {
        if trigger_reasons.is_empty() {
            trigger_reasons.push(format!(
                "Puntuación global de hardware baja ({score}/100) con gráfica integrada básica"
            ));
        }
        "light"
    } else {
        "normal"
    };

    HardwareProfile {
        recommended_mode: recommended_mode.to_string(),
        score,
        cpu_name: raw.cpu_name.clone(),
        physical_cores: raw.physical_cores,
        logical_threads: raw.logical_threads,
        cpu_generation,
        cpu_tier: cpu_tier.to_string(),
        has_avx2: raw.has_avx2,
        gpu_name: raw.gpu_name.clone(),
        gpu_vram_mb: raw.gpu_vram_mb,
        gpu_tier: gpu_tier.to_string(),
        total_ram_gb: raw.total_ram_gb,
        is_software_renderer,
        trigger_reasons,
    }
}

#[cfg(target_os = "windows")]
fn probe_native_hardware() -> RawHardwareProbe {
    let cpu_name = read_cpu_name_registry().unwrap_or_else(|| "Procesador x86_64".to_string());
    let logical_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let physical_cores = read_physical_cores_win32().unwrap_or(logical_threads);

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    let has_avx2 = std::arch::is_x86_feature_detected!("avx2");
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    let has_avx2 = false;

    let total_ram_gb = read_total_ram_gb_win32().unwrap_or(8.0);
    let (gpu_name, gpu_vendor_id, gpu_vram_mb, is_software_adapter) =
        read_best_gpu_dxgi().unwrap_or_else(|| ("Microsoft Basic Render Driver".to_string(), 0, 0, true));

    RawHardwareProbe {
        cpu_name,
        physical_cores,
        logical_threads,
        has_avx2,
        gpu_name,
        gpu_vendor_id,
        gpu_vram_mb,
        is_software_adapter,
        total_ram_gb,
    }
}

#[cfg(not(target_os = "windows"))]
fn probe_native_hardware() -> RawHardwareProbe {
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    RawHardwareProbe {
        cpu_name: "Unknown CPU".to_string(),
        physical_cores: threads,
        logical_threads: threads,
        has_avx2: false,
        gpu_name: "Integrated Graphics".to_string(),
        gpu_vendor_id: 0,
        gpu_vram_mb: 512,
        is_software_adapter: false,
        total_ram_gb: 8.0,
    }
}

#[cfg(target_os = "windows")]
fn read_cpu_name_registry() -> Option<String> {
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ,
    };

    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return None;
        }

        let mut buf = [0u16; 256];
        let mut byte_len = (buf.len() * 2) as u32;
        let mut reg_type = REG_SZ;
        let res = RegQueryValueExW(
            hkey,
            w!("ProcessorNameString"),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut byte_len),
        );
        let _ = RegCloseKey(hkey);
        if res.is_err() {
            return None;
        }
        let u16_len = (byte_len as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..u16_len])
            .trim_end_matches('\0')
            .trim()
            .to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

#[cfg(target_os = "windows")]
fn read_physical_cores_win32() -> Option<usize> {
    use windows::Win32::System::SystemInformation::{
        GetLogicalProcessorInformationEx, RelationProcessorCore,
        SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
    };

    unsafe {
        let mut len: u32 = 0;
        let _ = GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len);
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        if GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            Some(buf.as_mut_ptr() as *mut SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX),
            &mut len,
        )
        .is_err()
        {
            return None;
        }
        let mut count = 0usize;
        let mut offset = 0usize;
        while offset + std::mem::size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>() <= len as usize {
            let info = &*(buf.as_ptr().add(offset) as *const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX);
            if info.Size == 0 {
                break;
            }
            if info.Relationship == RelationProcessorCore {
                count += 1;
            }
            offset += info.Size as usize;
        }
        if count > 0 {
            Some(count)
        } else {
            None
        }
    }
}

#[cfg(target_os = "windows")]
fn read_total_ram_gb_win32() -> Option<f32> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    unsafe {
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if GlobalMemoryStatusEx(&mut status).is_ok() && status.ullTotalPhys > 0 {
            let gb = (status.ullTotalPhys as f64) / (1024.0 * 1024.0 * 1024.0);
            Some(gb as f32)
        } else {
            None
        }
    }
}

#[cfg(target_os = "windows")]
fn read_best_gpu_dxgi() -> Option<(String, u32, u64, bool)> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };

    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut best_hw: Option<(String, u32, u64, bool)> = None;
        let mut best_sw: Option<(String, u32, u64, bool)> = None;

        for idx in 0..16 {
            let Ok(adapter) = factory.EnumAdapters1(idx) else {
                break;
            };
            let Ok(desc) = adapter.GetDesc1() else {
                continue;
            };
            let name_end = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..name_end])
                .trim()
                .to_string();
            let vram_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
            let is_sw = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0
                || name.to_ascii_lowercase().contains("basic render");

            let candidate = (name, desc.VendorId, vram_mb, is_sw);
            if is_sw {
                if best_sw.is_none() {
                    best_sw = Some(candidate);
                }
            } else {
                let replace = match &best_hw {
                    None => true,
                    Some((_, _, best_vram, _)) => vram_mb > *best_vram,
                };
                if replace {
                    best_hw = Some(candidate);
                }
            }
        }

        best_hw.or(best_sw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_modern_intel_hx_with_uhd_and_16gb_as_normal() {
        let prof = evaluate_hardware_profile(&RawHardwareProbe {
            cpu_name: "Intel(R) Core(TM) i5-13450HX".to_string(),
            physical_cores: 10,
            logical_threads: 16,
            has_avx2: true,
            gpu_name: "Intel(R) UHD Graphics".to_string(),
            gpu_vendor_id: 0x8086,
            gpu_vram_mb: 128,
            is_software_adapter: false,
            total_ram_gb: 16.0,
        });
        assert_eq!(prof.cpu_generation, Some(13));
        assert_eq!(prof.cpu_tier, "high");
        assert_eq!(prof.gpu_tier, "modern_igpu");
        assert_eq!(prof.recommended_mode, "normal");
    }

    #[test]
    fn classifies_modern_intel_hx_with_rtx4050_as_high_score_normal() {
        let prof = evaluate_hardware_profile(&RawHardwareProbe {
            cpu_name: "Intel(R) Core(TM) i5-13450HX".to_string(),
            physical_cores: 10,
            logical_threads: 16,
            has_avx2: true,
            gpu_name: "NVIDIA GeForce RTX 4050 Laptop GPU".to_string(),
            gpu_vendor_id: 0x10DE,
            gpu_vram_mb: 6144,
            is_software_adapter: false,
            total_ram_gb: 16.0,
        });
        assert_eq!(prof.gpu_tier, "dedicated");
        assert_eq!(prof.recommended_mode, "normal");
        assert!(prof.score >= 90, "Expected score >= 90, got {}", prof.score);
    }

    #[test]
    fn classifies_legacy_broadwell_dual_core_i5_5200u_as_light() {
        let prof = evaluate_hardware_profile(&RawHardwareProbe {
            cpu_name: "Intel(R) Core(TM) i5-5200U CPU @ 2.20GHz".to_string(),
            physical_cores: 2,
            logical_threads: 4,
            has_avx2: true,
            gpu_name: "Intel(R) HD Graphics 5500".to_string(),
            gpu_vendor_id: 0x8086,
            gpu_vram_mb: 128,
            is_software_adapter: false,
            total_ram_gb: 8.0,
        });
        assert_eq!(prof.cpu_generation, Some(5));
        assert_eq!(prof.cpu_tier, "low");
        assert_eq!(prof.gpu_tier, "legacy_igpu");
        assert_eq!(prof.recommended_mode, "light");
    }

    #[test]
    fn classifies_alder_lake_u_i5_1235u_with_iris_xe_and_8gb_as_normal() {
        let prof = evaluate_hardware_profile(&RawHardwareProbe {
            cpu_name: "12th Gen Intel(R) Core(TM) i5-1235U".to_string(),
            physical_cores: 10,
            logical_threads: 12,
            has_avx2: true,
            gpu_name: "Intel(R) Iris(R) Xe Graphics".to_string(),
            gpu_vendor_id: 0x8086,
            gpu_vram_mb: 128,
            is_software_adapter: false,
            total_ram_gb: 8.0,
        });
        assert_eq!(prof.cpu_generation, Some(12));
        assert_eq!(prof.cpu_tier, "high");
        assert_eq!(prof.gpu_tier, "modern_igpu");
        assert_eq!(prof.recommended_mode, "normal");
    }

    #[test]
    fn classifies_celeron_n4020_4gb_no_avx2_as_light() {
        let prof = evaluate_hardware_profile(&RawHardwareProbe {
            cpu_name: "Intel(R) Celeron(R) N4020 CPU @ 1.10GHz".to_string(),
            physical_cores: 2,
            logical_threads: 2,
            has_avx2: false,
            gpu_name: "Intel(R) UHD Graphics 600".to_string(),
            gpu_vendor_id: 0x8086,
            gpu_vram_mb: 128,
            is_software_adapter: false,
            total_ram_gb: 4.0,
        });
        assert_eq!(prof.cpu_tier, "legacy");
        assert_eq!(prof.recommended_mode, "light");
        assert!(!prof.trigger_reasons.is_empty());
    }

    #[test]
    fn classifies_amd_ryzen_5_5600h_8gb_as_normal() {
        let prof = evaluate_hardware_profile(&RawHardwareProbe {
            cpu_name: "AMD Ryzen 5 5600H with Radeon Graphics".to_string(),
            physical_cores: 6,
            logical_threads: 12,
            has_avx2: true,
            gpu_name: "AMD Radeon(TM) Graphics".to_string(),
            gpu_vendor_id: 0x1002,
            gpu_vram_mb: 512,
            is_software_adapter: false,
            total_ram_gb: 8.0,
        });
        assert_eq!(prof.cpu_tier, "high");
        assert_eq!(prof.gpu_tier, "modern_igpu");
        assert_eq!(prof.recommended_mode, "normal");
    }

    #[test]
    fn classifies_haswell_4c_with_gtx1650_and_8gb_as_normal() {
        let prof = evaluate_hardware_profile(&RawHardwareProbe {
            cpu_name: "Intel(R) Core(TM) i5-4590 CPU @ 3.30GHz".to_string(),
            physical_cores: 4,
            logical_threads: 4,
            has_avx2: true,
            gpu_name: "NVIDIA GeForce GTX 1650".to_string(),
            gpu_vendor_id: 0x10DE,
            gpu_vram_mb: 4096,
            is_software_adapter: false,
            total_ram_gb: 8.0,
        });
        assert_eq!(prof.cpu_tier, "mid");
        assert_eq!(prof.gpu_tier, "dedicated");
        assert_eq!(prof.recommended_mode, "normal");
    }

    #[test]
    fn classifies_software_basic_render_driver_as_light() {
        let prof = evaluate_hardware_profile(&RawHardwareProbe {
            cpu_name: "Intel(R) Core(TM) i7-10700K CPU @ 3.80GHz".to_string(),
            physical_cores: 8,
            logical_threads: 16,
            has_avx2: true,
            gpu_name: "Microsoft Basic Render Driver".to_string(),
            gpu_vendor_id: 0x1414,
            gpu_vram_mb: 0,
            is_software_adapter: true,
            total_ram_gb: 16.0,
        });
        assert!(prof.is_software_renderer);
        assert_eq!(prof.gpu_tier, "software");
        assert_eq!(prof.recommended_mode, "light");
    }
}
