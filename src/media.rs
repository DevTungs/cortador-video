//! ffprobe / ffmpeg: metadados, frame de preview (com as edições aplicadas) e reprodução.
use crate::edit::Graph;
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};

pub const PREVIEW_H: u32 = 360;

pub struct Media { pub path: PathBuf, pub dur: f64, pub fps: f64, pub src_w: u32, pub src_h: u32, pub has_audio: bool }

pub fn probe(path: &Path) -> Result<Media, String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0",
               "-show_entries", "stream=width,height,r_frame_rate:stream_side_data=rotation:format=duration",
               "-of", "default=nw=1"])
        .arg(path).output().map_err(|e| format!("ffprobe não encontrado: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(str::to_owned);
    let num = |k: &str| get(k).and_then(|s| s.parse::<f64>().ok());
    let (mut w, mut h) = (num("width").ok_or("arquivo sem vídeo")? as u32, num("height").ok_or("arquivo sem vídeo")? as u32);
    let dur = num("duration").filter(|d| *d > 0.0).ok_or("duração desconhecida")?;
    if num("rotation").is_some_and(|r| (r.abs() as i64 / 90) % 2 == 1) { std::mem::swap(&mut w, &mut h) }
    let fps = get("r_frame_rate").and_then(|s| {
        let (a, b) = s.split_once('/')?;
        Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)
    }).filter(|f| f.is_finite() && *f > 0.0).unwrap_or(30.0);
    let has_audio = Command::new("ffprobe").args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
        .arg(path).output().is_ok_and(|o| !o.stdout.is_empty());
    Ok(Media { path: path.into(), dur, fps, src_w: w, src_h: h, has_audio })
}

/// Miniatura BGRA `w`×`h` (sem edições; é a linha do tempo).
pub fn thumb(path: &Path, t: f64, w: u32, h: u32) -> Option<Vec<u8>> {
    let out = Command::new("ffmpeg").args(["-v", "error", "-nostdin", "-ss", &format!("{t:.3}"), "-i"]).arg(path)
        .args(["-frames:v", "1", "-an", "-vf", &format!("scale={w}:{h}"), "-f", "rawvideo", "-pix_fmt", "bgra", "-"])
        .stdout(Stdio::piped()).stderr(Stdio::null()).output().ok()?;
    (out.stdout.len() == (w * h * 4) as usize).then_some(out.stdout)
}

/// Quadro do preview em `t`, já com o grafo de edição. Devolve (largura, altura, BGRA).
pub fn grab(path: &Path, t: f64, g: &Graph) -> Option<(u32, u32, Vec<u8>)> {
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-nostdin", "-ss", &format!("{t:.3}"), "-i"]).arg(path);
    for x in &g.extra { c.arg("-i").arg(x); }
    c.args(["-filter_complex", &g.filter, "-map", "[v]", "-frames:v", "1", "-an", "-f", "image2pipe", "-c:v", "bmp", "-"]);
    let out = c.stdout(Stdio::piped()).stderr(Stdio::null()).output().ok()?;
    let im = image::load_from_memory_with_format(&out.stdout, image::ImageFormat::Bmp).ok()?.to_rgba8();
    let (w, h) = im.dimensions();
    let mut px = im.into_raw();
    px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2)); // RGBA -> BGRA
    Some((w, h, px))
}

pub fn to_image(w: u32, h: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    // o gpui espera BGRA; o tipo Rgba do `image` é só o contêiner.
    let buf = RgbaImage::from_raw(w, h, bgra)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buf)])))
}

pub struct Player {
    child: Child,
    audio: Option<Child>, // ffmpeg separado: se o áudio falhar, o vídeo continua
    frame: Arc<Mutex<Option<Vec<u8>>>>,
    count: Arc<AtomicU64>,
    done: Arc<AtomicBool>,
}

impl Player {
    pub fn take_frame(&self) -> Option<Vec<u8>> { self.frame.lock().unwrap().take() }
    pub fn count(&self) -> u64 { self.count.load(Relaxed) }
    pub fn done(&self) -> bool { self.done.load(Relaxed) }
    pub fn kill(self) {} // o Drop mata os processos
}

impl Drop for Player {
    fn drop(&mut self) {
        for c in std::iter::once(&mut self.child).chain(self.audio.as_mut()) { let _ = c.kill(); let _ = c.wait(); }
    }
}

/// Saída de áudio do ffmpeg: pulse (PipeWire/PulseAudio) se existir, senão alsa.
fn audio_out() -> &'static str {
    static OUT: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    OUT.get_or_init(|| {
        let d = Command::new("ffmpeg").args(["-hide_banner", "-devices"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if d.contains(" pulse ") || !d.contains(" alsa ") { "pulse" } else { "alsa" }
    })
}

/// Decodifica em tempo real (`-re`) a partir de `t` com `g` (que já escala para `w`×`h`).
/// `audio` = (duração a tocar, filtro de áudio opcional); processo próprio, no mesmo ritmo.
pub fn play(path: &Path, t: f64, w: u32, h: u32, g: &Graph, audio: Option<(f64, String)>) -> Result<Player, String> {
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-nostdin", "-ss", &format!("{t:.3}"), "-re", "-i"]).arg(path);
    for x in &g.extra { c.arg("-i").arg(x); }
    c.args(["-filter_complex", &g.filter, "-map", "[v]", "-an", "-f", "rawvideo", "-pix_fmt", "bgra", "-"])
        .stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = c.spawn().map_err(|e| format!("ffmpeg não encontrado: {e}"))?;
    let audio = audio.and_then(|(d, af)| {
        let mut a = Command::new("ffmpeg");
        a.args(["-v", "error", "-nostdin", "-re", "-ss", &format!("{t:.3}"), "-t", &format!("{d:.3}"), "-i"]).arg(path).args(["-vn", "-map", "0:a:0"]);
        if !af.is_empty() { a.args(["-af", &af]); }
        a.args(["-f", audio_out(), "-buffer_duration", "100", "default"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()
    });
    let mut out = child.stdout.take().unwrap();
    let (frame, count, done) = (Arc::new(Mutex::new(None)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
    let (f2, c2, d2) = (frame.clone(), count.clone(), done.clone());
    std::thread::spawn(move || {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        while out.read_exact(&mut buf).is_ok() {
            *f2.lock().unwrap() = Some(buf.clone());
            c2.fetch_add(1, Relaxed);
        }
        d2.store(true, Relaxed);
    });
    Ok(Player { child, audio, frame, count, done })
}
