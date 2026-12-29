//! Detecção de GPU e escolha do encoder de hardware (testado de verdade com um encode mínimo).
use std::{fs, path::Path, process::{Command, Stdio}};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Backend { Vaapi, Nvenc, Amf, Vulkan, Cpu }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Codec { H264, Hevc }

#[derive(Clone, Debug)]
pub struct Gpu { pub vendor: u32, pub name: String, pub node: Option<String>, pub slot: String, pub driver: String }

#[derive(Clone, Debug)]
pub struct Encoder { pub backend: Backend, pub node: Option<String> }

#[derive(Clone, Debug)]
pub struct Gpus { pub list: Vec<Gpu>, pub h264: Encoder, pub hevc: Encoder, pub notes: Vec<String> }

/// Um jeito de rodar o ffmpeg: opções antes do `-i` (decode), filtro final (`tail`, ex. hwupload) e codec.
pub struct Attempt { pub pre: Vec<String>, pub tail: String, pub post: Vec<String>, pub label: String }

impl Gpus {
    pub fn encoder(&self, c: Codec) -> &Encoder { if c == Codec::H264 { &self.h264 } else { &self.hevc } }
}

pub fn enc_name(b: Backend, c: Codec) -> &'static str {
    match (b, c) {
        (Backend::Vaapi, Codec::H264) => "h264_vaapi", (Backend::Vaapi, Codec::Hevc) => "hevc_vaapi",
        (Backend::Nvenc, Codec::H264) => "h264_nvenc", (Backend::Nvenc, Codec::Hevc) => "hevc_nvenc",
        (Backend::Amf, Codec::H264) => "h264_amf", (Backend::Amf, Codec::Hevc) => "hevc_amf",
        (Backend::Vulkan, Codec::H264) => "h264_vulkan", (Backend::Vulkan, Codec::Hevc) => "hevc_vulkan",
        (Backend::Cpu, Codec::H264) => "libx264", (Backend::Cpu, Codec::Hevc) => "libx265",
    }
}

fn v(a: &[&str]) -> Vec<String> { a.iter().map(|s| s.to_string()).collect() }

/// Tentativas em ordem: 1ª = decode+encode na GPU; última = decode em CPU + encode na GPU.
pub fn attempts(e: &Encoder, c: Codec) -> Vec<Attempt> {
    let n = enc_name(e.backend, c);
    let node = e.node.clone().unwrap_or_default();
    let mk = |pre: Vec<String>, tail: &str, post: Vec<String>, what: &str| Attempt { pre, tail: tail.into(), post, label: format!("{n} ({what})") };
    match e.backend {
        Backend::Vaapi => vec![
            mk(v(&["-hwaccel", "vaapi", "-hwaccel_device", &node, "-hwaccel_output_format", "vaapi"]), "",
               v(&["-c:v", n, "-qp", "22"]), "GPU decode+encode"),
            mk(v(&["-init_hw_device", &format!("vaapi=va:{node}"), "-filter_hw_device", "va"]), "format=nv12,hwupload",
               v(&["-c:v", n, "-qp", "22"]), "GPU encode"),
        ],
        Backend::Nvenc => {
            let q = ["-c:v", n, "-preset", "p5", "-rc", "vbr", "-cq", "23", "-b:v", "0"];
            vec![
                mk(v(&["-hwaccel", "cuda", "-hwaccel_output_format", "cuda"]), "", v(&q), "GPU decode+encode"),
                mk(vec![], "format=yuv420p", v(&q), "GPU encode"),
            ]
        }
        Backend::Amf => vec![mk(vec![], "format=yuv420p",
            v(&["-c:v", n, "-quality", "quality", "-rc", "cqp", "-qp_i", "22", "-qp_p", "22"]), "GPU encode")],
        Backend::Vulkan => vec![mk(v(&["-init_hw_device", "vulkan=vk", "-filter_hw_device", "vk"]), "format=nv12,hwupload",
            v(&["-c:v", n, "-qp", "23"]), "GPU encode")],
        Backend::Cpu => vec![mk(vec![], "format=yuv420p", v(&["-c:v", n, "-crf", "21", "-preset", "veryfast"]), "CPU")],
    }
}

/// Encode de 3 frames com a tentativa "decode em CPU": prova que o driver/encoder funciona.
fn works(e: &Encoder, c: Codec) -> Result<(), String> {
    let a = attempts(e, c).pop().unwrap();
    Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin"]).args(&a.pre)
        .args(["-f", "lavfi", "-i", "color=c=black:s=640x360:d=0.3:r=10"])
        .args(if a.tail.is_empty() { vec![] } else { vec!["-vf", a.tail.as_str()] }).args(&a.post)
        .args(["-f", "null", "-"])
        .stdout(Stdio::null()).stderr(Stdio::piped())
        .output().map_err(|e| format!("ffmpeg não executou: {e}"))
        .and_then(|o| if o.status.success() { Ok(()) } else {
            let t = String::from_utf8_lossy(&o.stderr);
            Err(t.lines().rev().filter(|l| !l.trim().is_empty()).take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" / "))
        })
}

fn lspci_name(slot: &str, vendor: u32) -> String {
    let vname = match vendor { 0x1002 => "AMD", 0x10de => "NVIDIA", 0x8086 => "Intel", _ => "GPU" };
    let out = Command::new("lspci").args(["-s", slot, "-mm"]).output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    // formato: slot "classe" "fabricante" "dispositivo" ...
    let dev = out.split('"').nth(5).unwrap_or("").trim();
    let dev = match (dev.rfind('['), dev.rfind(']')) {
        (Some(a), Some(b)) if a < b => &dev[a + 1..b], _ => dev,
    };
    if dev.is_empty() { format!("{vname} GPU") } else if dev.starts_with(vname) { dev.into() } else { format!("{vname} {dev}") }
}

fn hex(p: &Path) -> Option<u32> {
    u32::from_str_radix(fs::read_to_string(p).ok()?.trim().trim_start_matches("0x"), 16).ok()
}

pub fn list_gpus() -> Vec<Gpu> {
    let nodes: Vec<(String, String)> = fs::read_dir("/sys/class/drm").into_iter().flatten().flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            if !n.starts_with("renderD") { return None }
            let slot = fs::canonicalize(e.path().join("device")).ok()?.file_name()?.to_string_lossy().into_owned();
            Some((slot, format!("/dev/dri/{n}")))
        }).collect();
    let mut gpus: Vec<Gpu> = fs::read_dir("/sys/bus/pci/devices").into_iter().flatten().flatten()
        .filter(|e| hex(&e.path().join("class")).is_some_and(|c| c >> 16 == 0x03))
        .filter_map(|e| {
            let vendor = hex(&e.path().join("vendor"))?;
            let slot = e.file_name().to_string_lossy().into_owned();
            let node = nodes.iter().find(|(s, _)| *s == slot).map(|(_, n)| n.clone());
            let driver = fs::read_link(e.path().join("driver")).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
            Some(Gpu { vendor, name: lspci_name(&slot, vendor), node, slot, driver })
        }).collect();
    // NVIDIA primeiro (NVENC), depois AMD, depois Intel/outros.
    gpus.sort_by_key(|g| match g.vendor { 0x10de => 0, 0x1002 => 1, _ => 2 });
    gpus
}

fn pick(list: &[Gpu], c: Codec, notes: &mut Vec<String>) -> Encoder {
    for g in list {
        let backends: &[Backend] = match g.vendor {
            0x10de => &[Backend::Nvenc],
            0x1002 => &[Backend::Vaapi, Backend::Amf, Backend::Vulkan],
            _ => &[Backend::Vaapi, Backend::Vulkan],
        };
        for &backend in backends {
            if backend == Backend::Vaapi && g.node.is_none() { continue }
            let e = Encoder { backend, node: g.node.clone() };
            match works(&e, c) {
                Ok(()) => return e,
                Err(m) => notes.push(format!("{} {}: {m}", if c == Codec::H264 { "H.264" } else { "H.265" }, enc_name(backend, c))),
            }
        }
    }
    Encoder { backend: Backend::Cpu, node: None }
}

pub fn detect() -> Gpus {
    let list = list_gpus();
    let mut notes = vec![];
    let (h264, hevc) = (pick(&list, Codec::H264, &mut notes), pick(&list, Codec::Hevc, &mut notes));
    Gpus { list, h264, hevc, notes }
}
