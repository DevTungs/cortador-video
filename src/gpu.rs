//! Detecção de GPU e dos encoders de hardware (cada um testado de verdade com um encode mínimo).
use std::{fs, io::Read, path::Path, process::{Command, Stdio}, time::{Duration, Instant}};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Backend { Vaapi, Nvenc, Amf, Vulkan, Cpu }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Codec { H264, Hevc }

impl Backend {
    pub const ALL: [Backend; 5] = [Backend::Cpu, Backend::Vaapi, Backend::Vulkan, Backend::Nvenc, Backend::Amf];
    pub fn name(self) -> &'static str {
        match self { Backend::Cpu => "CPU (x264 / x265)", Backend::Vaapi => "VAAPI (AMD / Intel)", Backend::Vulkan => "Vulkan Video",
            Backend::Nvenc => "NVENC (NVIDIA)", Backend::Amf => "AMF (AMD proprietário)" }
    }
    pub fn key(self) -> &'static str {
        match self { Backend::Cpu => "cpu", Backend::Vaapi => "vaapi", Backend::Vulkan => "vulkan", Backend::Nvenc => "nvenc", Backend::Amf => "amf" }
    }
    pub fn from_key(k: &str) -> Option<Backend> { Backend::ALL.into_iter().find(|b| b.key() == k) }
}

#[derive(Clone, Debug)]
pub struct Gpu { pub vendor: u32, pub name: String, pub node: Option<String>, pub slot: String, pub driver: String }

#[derive(Clone, Debug)]
pub struct Encoder { pub backend: Backend, pub node: Option<String> }

/// Resultado do teste de um encoder (`err` = None: funciona).
#[derive(Clone, Debug)]
pub struct Cap { pub backend: Backend, pub gpu: usize, pub codec: Codec, pub err: Option<String> }

#[derive(Clone, Debug)]
pub struct Gpus { pub list: Vec<Gpu>, pub caps: Vec<Cap>, pub h264: Encoder, pub hevc: Encoder, pub notes: Vec<String> }

/// Um jeito de rodar o ffmpeg: opções antes do `-i` (decode), filtro final (`tail`, ex. hwupload) e codec.
pub struct Attempt { pub pre: Vec<String>, pub tail: String, pub post: Vec<String>, pub label: String }

impl Gpus {
    pub fn encoder(&self, c: Codec) -> &Encoder { if c == Codec::H264 { &self.h264 } else { &self.hevc } }

    /// `choice` None = automático (o melhor que funciona). Err = o motivo de o escolhido não estar disponível.
    pub fn resolve(&self, choice: Option<Backend>, c: Codec) -> Result<Encoder, String> {
        match choice {
            None => Ok(self.encoder(c).clone()),
            Some(b) => self.avail(b, c).map(|node| Encoder { backend: b, node }),
        }
    }

    /// Ok(nó DRM da GPU que serve) ou Err(motivo).
    pub fn avail(&self, b: Backend, c: Codec) -> Result<Option<String>, String> {
        if b == Backend::Cpu { return Ok(None) }
        let mut why = None;
        for x in self.caps.iter().filter(|x| x.backend == b && x.codec == c) {
            match &x.err { None => return Ok(self.list[x.gpu].node.clone()), Some(m) => why = Some(m.clone()) }
        }
        Err(why.unwrap_or_else(|| "não existe nesta GPU".into()))
    }

    /// Nome da GPU que atende (b, c).
    pub fn gpu_of(&self, b: Backend, c: Codec) -> Option<&str> {
        self.caps.iter().find(|x| x.backend == b && x.codec == c && x.err.is_none()).map(|x| self.list[x.gpu].name.as_str())
    }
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

/// Tentativas em ordem: da que usa mais a GPU (decode + filtros + encode) até "decode por software".
/// A última sempre é a que `works` usa no teste (entrada sintética, sem decode por GPU).
/// Rótulos de GPU não podem conter a palavra "CPU" (os testes e o aviso de fallback dependem disso).
pub fn attempts(e: &Encoder, c: Codec) -> Vec<Attempt> {
    let n = enc_name(e.backend, c);
    let node = e.node.clone().unwrap_or_default();
    let mk = |pre: Vec<String>, tail: &str, post: Vec<String>, what: &str| Attempt { pre, tail: tail.into(), post, label: format!("{n} ({what})") };
    match e.backend {
        Backend::Vaapi => {
            let (qp, dev) = (v(&["-c:v", n, "-qp", "22"]), format!("vaapi=va:{node}"));
            vec![
                mk(v(&["-hwaccel", "vaapi", "-hwaccel_device", &node, "-hwaccel_output_format", "vaapi"]), "", qp.clone(), "GPU decode+encode"),
                mk(v(&["-init_hw_device", &dev, "-hwaccel", "vaapi", "-hwaccel_device", "va", "-filter_hw_device", "va"]), "format=nv12,hwupload", qp.clone(), "GPU decode+encode, filtros por software"),
                mk(v(&["-init_hw_device", &dev, "-filter_hw_device", "va"]), "format=nv12,hwupload", qp, "GPU encode, decode por software"),
            ]
        }
        Backend::Nvenc => {
            let q = v(&["-c:v", n, "-preset", "p5", "-rc", "vbr", "-cq", "23", "-b:v", "0"]);
            vec![
                mk(v(&["-hwaccel", "cuda", "-hwaccel_output_format", "cuda"]), "", q.clone(), "GPU decode+encode"),
                mk(v(&["-hwaccel", "cuda"]), "format=yuv420p", q.clone(), "GPU decode+encode, filtros por software"),
                mk(vec![], "format=yuv420p", q, "GPU encode, decode por software"),
            ]
        }
        Backend::Amf => vec![mk(vec![], "format=yuv420p",
            v(&["-c:v", n, "-quality", "quality", "-rc", "cqp", "-qp_i", "22", "-qp_p", "22"]), "GPU encode, decode por software")],
        Backend::Vulkan => vec![mk(v(&["-init_hw_device", "vulkan=vk", "-filter_hw_device", "vk"]), "format=nv12,hwupload",
            v(&["-c:v", n, "-qp", "23"]), "GPU encode, decode por software")],
        Backend::Cpu => vec![mk(vec![], "format=yuv420p", v(&["-c:v", n, "-crf", "21", "-preset", "veryfast"]), "CPU")],
    }
}

/// Encode de 3 frames com a tentativa "decode por software": prova que o driver/encoder funciona.
fn works(e: &Encoder, c: Codec) -> Result<(), String> {
    let a = attempts(e, c).pop().unwrap();
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin"]).args(&a.pre)
        .args(["-f", "lavfi", "-i", "color=c=black:s=640x360:d=0.3:r=10"])
        .args(if a.tail.is_empty() { vec![] } else { vec!["-vf", a.tail.as_str()] }).args(&a.post)
        .args(["-f", "null", "-"])
        .stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("ffmpeg não executou: {e}"))?;
    let mut err = child.stderr.take().unwrap();
    let rd = std::thread::spawn(move || { let mut s = String::new(); let _ = err.read_to_string(&mut s); s });
    let t0 = Instant::now();
    let ok = loop { // driver travado não pode travar o app
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) if t0.elapsed() < Duration::from_secs(25) => std::thread::sleep(Duration::from_millis(20)),
            _ => { let _ = child.kill(); let _ = child.wait(); break false }
        }
    };
    let t = rd.join().unwrap_or_default();
    if ok { return Ok(()) }
    let m = t.lines().rev().filter(|l| !l.trim().is_empty()).take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" / ");
    let m = if m.is_empty() { "o ffmpeg não terminou o teste".to_string() } else { m };
    Err(if e.backend == Backend::Vulkan { format!("{m} (o driver Vulkan desta GPU não deve oferecer codificação de vídeo)") } else { m })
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

fn backends(vendor: u32) -> &'static [Backend] {
    match vendor {
        0x10de => &[Backend::Nvenc, Backend::Vulkan],
        0x1002 => &[Backend::Vaapi, Backend::Amf, Backend::Vulkan],
        _ => &[Backend::Vaapi, Backend::Vulkan],
    }
}

pub fn detect() -> Gpus {
    let list = list_gpus();
    let mut jobs = vec![];
    for (i, g) in list.iter().enumerate() {
        for &b in backends(g.vendor) {
            if b == Backend::Vaapi && g.node.is_none() { continue }
            for c in [Codec::H264, Codec::Hevc] { jobs.push((i, Encoder { backend: b, node: g.node.clone() }, c)) }
        }
    }
    // todos os testes ao mesmo tempo (cada um dura ~0,3 s; um driver quebrado não atrasa os outros)
    let hs: Vec<_> = jobs.into_iter().map(|(i, e, c)| std::thread::spawn(move || Cap { backend: e.backend, gpu: i, codec: c, err: works(&e, c).err() })).collect();
    let caps: Vec<Cap> = hs.into_iter().filter_map(|h| h.join().ok()).collect();
    let mut notes = vec![];
    let pick = |c: Codec| caps.iter().find(|x| x.codec == c && x.err.is_none())
        .map(|x| Encoder { backend: x.backend, node: list[x.gpu].node.clone() })
        .unwrap_or(Encoder { backend: Backend::Cpu, node: None });
    for x in caps.iter().filter(|x| x.err.is_some()) {
        notes.push(format!("{} {}: {}", if x.codec == Codec::H264 { "H.264" } else { "H.265" }, enc_name(x.backend, x.codec), x.err.clone().unwrap()));
    }
    let (h264, hevc) = (pick(Codec::H264), pick(Codec::Hevc));
    Gpus { list, caps, h264, hevc, notes }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake() -> Gpus {
        let g = Gpu { vendor: 0x1002, name: "AMD Teste".into(), node: Some("/dev/dri/renderD128".into()), slot: "0".into(), driver: "amdgpu".into() };
        let cap = |backend, codec, err: Option<&str>| Cap { backend, gpu: 0, codec, err: err.map(String::from) };
        let vaapi = Encoder { backend: Backend::Vaapi, node: g.node.clone() };
        Gpus { list: vec![g], caps: vec![cap(Backend::Vaapi, Codec::H264, None), cap(Backend::Vulkan, Codec::H264, Some("sem suporte")), cap(Backend::Vaapi, Codec::Hevc, Some("sem hevc"))],
               h264: vaapi, hevc: Encoder { backend: Backend::Cpu, node: None }, notes: vec![] }
    }

    #[test]
    fn escolha_explicita_do_encoder() {
        let g = fake();
        assert_eq!(g.resolve(None, Codec::H264).unwrap().backend, Backend::Vaapi);
        assert_eq!(g.resolve(Some(Backend::Vaapi), Codec::H264).unwrap().node.as_deref(), Some("/dev/dri/renderD128"));
        assert_eq!(g.resolve(Some(Backend::Cpu), Codec::Hevc).unwrap().backend, Backend::Cpu);
        assert_eq!(g.resolve(Some(Backend::Vulkan), Codec::H264).unwrap_err(), "sem suporte");
        assert_eq!(g.resolve(Some(Backend::Vaapi), Codec::Hevc).unwrap_err(), "sem hevc");
        assert!(g.resolve(Some(Backend::Nvenc), Codec::H264).is_err(), "backend nunca testado não pode ser aceito");
        assert_eq!(g.gpu_of(Backend::Vaapi, Codec::H264), Some("AMD Teste"));
    }

    #[test]
    fn rotulos_de_gpu_nao_citam_cpu() {
        // o aviso de "caiu para a CPU" e os testes dependem disso
        for b in [Backend::Vaapi, Backend::Nvenc, Backend::Amf, Backend::Vulkan] {
            let e = Encoder { backend: b, node: Some("/dev/dri/renderD128".into()) };
            for a in attempts(&e, Codec::H264) { assert!(!a.label.contains("CPU") && !a.label.starts_with("libx"), "{}", a.label) }
        }
    }
}
