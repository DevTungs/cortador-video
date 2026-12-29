//! Varredura do sistema: o que há de GPU, driver, ffmpeg e VAAPI/NVENC/Vulkan/ROCm, o que falta e como instalar.
use crate::gpu::{Backend, Codec, Gpus, enc_name};
use std::{fs, process::Command};

#[derive(Clone, Copy, PartialEq)]
pub enum Level { Ok, Warn, Bad, Info }

#[derive(Clone)]
pub struct Check { pub level: Level, pub title: String, pub detail: String, pub fix: Option<String> }

#[derive(Clone, Copy, PartialEq)]
enum Family { Arch, Fedora, Debian, Suse, Other }

fn os() -> (Family, String) {
    let t = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let get = |k: &str| t.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(|v| v.trim_matches('"').to_lowercase()).unwrap_or_default();
    let ids = format!("{} {}", get("ID"), get("ID_LIKE"));
    let name = t.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| v.trim_matches('"').to_string()).unwrap_or_else(|| "Linux".into());
    let has = |w: &[&str]| w.iter().any(|x| ids.split_whitespace().any(|i| i == *x));
    let f = if has(&["arch", "cachyos", "manjaro", "endeavouros"]) { Family::Arch }
        else if has(&["fedora", "rhel", "centos", "nobara"]) { Family::Fedora }
        else if has(&["debian", "ubuntu", "linuxmint", "pop"]) { Family::Debian }
        else if has(&["suse", "opensuse", "opensuse-tumbleweed"]) { Family::Suse } else { Family::Other };
    (f, name)
}

fn out(cmd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(cmd).args(args).output().ok()?;
    Some(format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

fn ck(level: Level, title: impl Into<String>, detail: impl Into<String>, fix: Option<String>) -> Check {
    Check { level, title: title.into(), detail: detail.into(), fix }
}

fn fix_ffmpeg(f: Family) -> String {
    match f {
        Family::Arch => "sudo pacman -S --needed ffmpeg".into(),
        Family::Fedora => "# habilite o RPM Fusion (free) e troque o ffmpeg-free pelo ffmpeg completo:\nsudo dnf install https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-$(rpm -E %fedora).noarch.rpm\nsudo dnf swap ffmpeg-free ffmpeg --allowerasing".into(),
        Family::Debian => "sudo apt install ffmpeg".into(),
        Family::Suse => "# use o repositório Packman para um ffmpeg com todos os codecs\nsudo zypper install --allow-vendor-change ffmpeg".into(),
        Family::Other => "Instale o ffmpeg completo (com VAAPI/NVENC) pelo gerenciador da sua distribuição.".into(),
    }
}

fn fix_vaapi(f: Family, vendor: u32) -> String {
    let intel = vendor == 0x8086;
    match f {
        Family::Arch => if intel { "sudo pacman -S --needed intel-media-driver libva-utils" } else { "sudo pacman -S --needed mesa libva-utils" }.into(),
        Family::Fedora => if intel { "sudo dnf install intel-media-driver libva-utils   # (RPM Fusion nonfree)" }
            else { "# H.264/H.265 por VAAPI precisam do driver 'freeworld' do RPM Fusion:\nsudo dnf swap mesa-va-drivers mesa-va-drivers-freeworld\nsudo dnf install libva-utils" }.into(),
        Family::Debian => if intel { "sudo apt install intel-media-va-driver-non-free vainfo" } else { "sudo apt install mesa-va-drivers vainfo" }.into(),
        Family::Suse => "# instale o Mesa e o libva-utils; os codecs vêm do repositório Packman\nsudo zypper install libva-utils Mesa-dri".into(),
        Family::Other => "Instale o driver VAAPI da sua GPU (Mesa ou intel-media-driver) e o pacote libva-utils.".into(),
    }
}

fn fix_nvidia(f: Family) -> String {
    match f {
        Family::Arch => "sudo pacman -S --needed nvidia-dkms nvidia-utils   # (ou nvidia / nvidia-open, conforme seu kernel)".into(),
        Family::Fedora => "# driver proprietário via RPM Fusion nonfree\nsudo dnf install akmod-nvidia xorg-x11-drv-nvidia-cuda".into(),
        Family::Debian => "sudo apt install nvidia-driver   # (Ubuntu: ubuntu-drivers autoinstall)".into(),
        Family::Suse => "# instale o driver NVIDIA G06 do repositório da NVIDIA (nvidia-video-G06 / nvidia-compute-utils-G06)".into(),
        Family::Other => "Instale o driver proprietário da NVIDIA (precisa da libnvidia-encode).".into(),
    }
}

pub fn run(g: &Gpus) -> Vec<Check> {
    let (fam, distro) = os();
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let mut v: Vec<Check> = vec![];
    v.push(ck(Level::Info, "Sistema", format!("{distro} · kernel {}", kernel.trim()), None));

    // ffmpeg e os encoders de hardware que ele traz
    match out("ffmpeg", &["-hide_banner", "-encoders"]) {
        None => v.push(ck(Level::Bad, "ffmpeg não encontrado", "O app depende do ffmpeg e do ffprobe no PATH.", Some(fix_ffmpeg(fam)))),
        Some(enc) => {
            let ver = out("ffmpeg", &["-version"]).and_then(|s| s.lines().next().map(str::to_owned)).unwrap_or_default();
            let found: Vec<&str> = ["h264_vaapi", "hevc_vaapi", "h264_nvenc", "hevc_nvenc", "h264_amf", "hevc_amf", "h264_vulkan", "hevc_vulkan"].into_iter().filter(|n| enc.contains(n)).collect();
            if found.is_empty() {
                v.push(ck(Level::Bad, "ffmpeg sem encoders de GPU", format!("{ver}\nEste ffmpeg foi compilado sem VAAPI/NVENC/AMF (comum no 'ffmpeg-free' do Fedora)."), Some(fix_ffmpeg(fam))));
            } else {
                v.push(ck(Level::Ok, "ffmpeg com encoders de GPU", format!("{ver}\nDisponíveis: {}", found.join(", ")), None));
            }
        }
    }

    if g.list.is_empty() { v.push(ck(Level::Bad, "Nenhuma GPU encontrada", "Não há controlador de vídeo PCI visível em /sys/bus/pci.", None)) }
    let (mut any_va, mut any_nv) = (false, false);
    for gpu in &g.list {
        let (vendor, expected): (&str, &[&str]) = match gpu.vendor { 0x1002 => ("AMD", &["amdgpu"]), 0x10de => ("NVIDIA", &["nvidia"]), 0x8086 => ("Intel", &["i915", "xe"]), _ => ("GPU", &[]) };
        let drv = if gpu.driver.is_empty() { "nenhum".to_string() } else { gpu.driver.clone() };
        let (level, extra, fix) = if gpu.driver.is_empty() {
            (Level::Bad, "Nenhum driver do kernel está carregado para esta GPU.".to_string(), if gpu.vendor == 0x10de { Some(fix_nvidia(fam)) } else { None })
        } else if gpu.vendor == 0x10de && gpu.driver != "nvidia" {
            (Level::Warn, format!("O driver '{drv}' (nouveau) não oferece NVENC. Instale o driver proprietário."), Some(fix_nvidia(fam)))
        } else if !expected.is_empty() && !expected.contains(&gpu.driver.as_str()) {
            (Level::Warn, format!("Driver '{drv}' não é o esperado ({}).", expected.join("/")), None)
        } else { (Level::Ok, String::new(), None) };
        v.push(ck(level, format!("{} ({vendor})", gpu.name), format!("slot {} · driver do kernel: {drv}{}", gpu.slot, if extra.is_empty() { String::new() } else { format!("\n{extra}") }), fix));

        if let Some(node) = &gpu.node {
            let acc = fs::OpenOptions::new().read(true).write(true).open(node);
            v.push(match acc {
                Ok(_) => ck(Level::Ok, format!("Acesso a {node}"), "Seu usuário pode usar o nó de renderização da GPU.", None),
                Err(e) => ck(Level::Bad, format!("Sem permissão em {node}"), format!("{e}"), Some("sudo usermod -aG render,video $USER   # e depois saia e entre na sessão".into())),
            });
        } else if gpu.vendor != 0x10de {
            v.push(ck(Level::Bad, "Sem nó de renderização", "Não existe /dev/dri/renderD* para esta GPU (driver ausente?).", None));
        }

        if gpu.vendor == 0x10de {
            any_nv = true;
            match out("nvidia-smi", &["--query-gpu=name,driver_version", "--format=csv,noheader"]) {
                None => v.push(ck(Level::Bad, "nvidia-smi não encontrado", "O driver proprietário da NVIDIA não está instalado.", Some(fix_nvidia(fam)))),
                Some(s) => v.push(ck(Level::Ok, "Driver NVIDIA", s.trim(), None)),
            }
            let enc = out("ldconfig", &["-p"]).is_some_and(|s| s.contains("libnvidia-encode"));
            v.push(if enc { ck(Level::Ok, "NVENC (libnvidia-encode)", "Biblioteca de codificação encontrada.", None) }
                else { ck(Level::Bad, "NVENC ausente", "libnvidia-encode.so não foi encontrada.", Some(fix_nvidia(fam))) });
        } else if let Some(node) = &gpu.node {
            any_va = true;
            match out("vainfo", &["--display", "drm", "--device", node]) {
                None => v.push(ck(Level::Warn, "vainfo não instalado", "Só serve para diagnóstico, mas ajuda a ver os perfis VAAPI.", Some(fix_vaapi(fam, gpu.vendor)))),
                Some(s) => {
                    let enc_of = |p: &str| s.lines().any(|l| l.contains(p) && (l.contains("EncSlice") || l.contains("EncSliceLP")));
                    let (h264, hevc) = (enc_of("VAProfileH264"), enc_of("VAProfileHEVC"));
                    let driver = s.lines().find(|l| l.contains("Driver version")).unwrap_or("").trim().to_string();
                    v.push(match (h264, hevc) {
                        (true, true) => ck(Level::Ok, "VAAPI: codificação H.264 e H.265", driver, None),
                        (false, false) => ck(Level::Bad, "VAAPI sem codificação de vídeo", format!("{driver}\nO driver VAAPI não oferece H.264/H.265 para codificar (no Fedora, o Mesa padrão remove esses codecs).\n{}", s.lines().rev().take(2).collect::<Vec<_>>().join(" / ")), Some(fix_vaapi(fam, gpu.vendor))),
                        (a, _) => ck(Level::Warn, format!("VAAPI: só {} codifica", if a { "H.264" } else { "H.265" }), driver, Some(fix_vaapi(fam, gpu.vendor))),
                    });
                }
            }
        }
    }

    // Vulkan (a interface do app também usa)
    match out("vulkaninfo", &["--summary"]) {
        None => v.push(ck(Level::Info, "Vulkan", "vulkaninfo não instalado (opcional). A interface do app usa Vulkan para desenhar.", None)),
        Some(s) => {
            let names: Vec<&str> = s.lines().filter_map(|l| l.trim().strip_prefix("deviceName")).map(|l| l.trim_start_matches([' ', '=']).trim()).collect();
            v.push(if names.is_empty() { ck(Level::Warn, "Vulkan sem dispositivos", "O driver Vulkan não listou nenhuma GPU.", None) }
                else { ck(Level::Ok, "Vulkan", names.join(" · "), None) });
            if let Some(e) = g.caps.iter().find(|c| c.backend == Backend::Vulkan && c.codec == Codec::H264).and_then(|c| c.err.clone()) {
                v.push(ck(Level::Info, "Vulkan Video: sem codificação nesta GPU", format!("{e}\nO Vulkan serve para vídeo só em GPUs/drivers com a extensão VK_KHR_video_encode (ex.: RDNA3+ com Mesa recente, NVIDIA 550+)."), None));
            }
        }
    }

    // ROCm: é o que o DaVinci usa para computar; este app codifica pelo bloco de vídeo da GPU
    if g.list.iter().any(|x| x.vendor == 0x1002) {
        let rocm = std::path::Path::new("/opt/rocm").exists() || out("rocminfo", &[]).is_some();
        v.push(ck(Level::Info, if rocm { "ROCm instalado" } else { "ROCm não instalado" },
            "O ROCm serve para computação (OpenCL/HIP). Este app não precisa dele: a exportação usa o codificador de vídeo da GPU (VCN) via VAAPI, que depende só do driver Mesa com os codecs habilitados.", None));
    }

    // Resultado dos testes reais de codificação
    for (c, n) in [(Codec::H264, "H.264"), (Codec::Hevc, "H.265")] {
        let e = g.encoder(c);
        v.push(if e.backend == Backend::Cpu {
            ck(Level::Bad, format!("{n}: só CPU"), if g.notes.iter().any(|x| x.starts_with(n)) { g.notes.iter().filter(|x| x.starts_with(n)).cloned().collect::<Vec<_>>().join("\n") } else { "Nenhum encoder de GPU foi testado.".into() }, None)
        } else { ck(Level::Ok, format!("{n}: GPU ({})", enc_name(e.backend, c)), "Teste de codificação real passou.", None) });
    }

    let gpu_ok = g.h264.backend != Backend::Cpu;
    let verdict = if gpu_ok { ck(Level::Ok, "Pronto: exportação por GPU disponível", format!("H.264 → {} · H.265 → {}", enc_name(g.h264.backend, Codec::H264), enc_name(g.hevc.backend, Codec::Hevc)), None) }
        else if let Some(c) = v.iter().find(|c| c.level == Level::Bad && c.fix.is_some()) { ck(Level::Bad, "GPU não utilizável para exportar", format!("Primeiro problema: {}", c.title), None) }
        else { ck(Level::Bad, "GPU não utilizável para exportar", "Veja os itens abaixo.", None) };
    let _ = any_va; let _ = any_nv;
    v.insert(0, verdict);
    v
}

pub fn text(v: &[Check]) -> String {
    v.iter().map(|c| {
        let tag = match c.level { Level::Ok => "[OK]  ", Level::Warn => "[AVISO]", Level::Bad => "[ERRO] ", Level::Info => "[INFO] " };
        format!("{tag} {}\n       {}{}", c.title, c.detail.replace('\n', "\n       "), c.fix.as_ref().map(|f| format!("\n       Como corrigir:\n         {}", f.replace('\n', "\n         "))).unwrap_or_default())
    }).collect::<Vec<_>>().join("\n\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn varredura_roda_e_comeca_com_o_veredito() {
        let g = crate::gpu::detect();
        let v = super::run(&g);
        eprintln!("{}", super::text(&v));
        assert!(v.len() >= 4 && v[0].title.contains("GPU"));
    }
}
