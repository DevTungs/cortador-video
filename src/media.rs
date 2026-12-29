//! ffprobe / ffmpeg: metadados, frame de preview e reprodução (sem áudio).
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

const PREVIEW_H: f64 = 360.0;

pub struct Media { pub path: PathBuf, pub dur: f64, pub fps: f64, pub w: u32, pub h: u32, pub has_audio: bool }

/// Um frame em `t` (usado só por `grab`).
fn ffmpeg_in(path: &Path, t: f64, w: u32, h: u32) -> Command {
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-nostdin", "-ss", &format!("{t:.3}")]);
    c.arg("-i").arg(path);
    c.args(["-frames:v", "1", "-an", "-vf", &format!("scale={w}:{h}"), "-f", "rawvideo", "-pix_fmt", "bgra", "-"]);
    c.stdout(Stdio::piped()).stderr(Stdio::null());
    c
}

pub fn probe(path: &Path) -> Result<Media, String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0",
               "-show_entries", "stream=width,height,r_frame_rate:stream_side_data=rotation:format=duration",
               "-of", "default=nw=1"])
        .arg(path).output().map_err(|e| format!("ffprobe não encontrado: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(str::to_owned);
    let num = |k: &str| get(k).and_then(|s| s.parse::<f64>().ok());
    let (mut w, mut h) = (num("width").ok_or("arquivo sem vídeo")?, num("height").ok_or("arquivo sem vídeo")?);
    let dur = num("duration").filter(|d| *d > 0.0).ok_or("duração desconhecida")?;
    if num("rotation").is_some_and(|r| (r.abs() as i64 / 90) % 2 == 1) { std::mem::swap(&mut w, &mut h) }
    let fps = get("r_frame_rate").and_then(|s| {
        let (a, b) = s.split_once('/')?;
        Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)
    }).filter(|f| f.is_finite() && *f > 0.0).unwrap_or(30.0);
    let has_audio = Command::new("ffprobe").args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
        .arg(path).output().is_ok_and(|o| !o.stdout.is_empty());
    let even = |x: f64| ((x / 2.0).round() as u32).max(1) * 2;
    Ok(Media { path: path.into(), dur, fps, w: even(w * PREVIEW_H / h), h: even(PREVIEW_H), has_audio })
}

/// Um frame BGRA no tempo `t`.
pub fn grab(path: &Path, t: f64, w: u32, h: u32) -> Option<Vec<u8>> {
    let out = ffmpeg_in(path, t, w, h).output().ok()?;
    (out.stdout.len() == (w * h * 4) as usize).then_some(out.stdout)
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

/// Decodifica em tempo real (`-re`) a partir de `t`; o chamador mata o processo ao parar.
pub fn play(path: &Path, t: f64, w: u32, h: u32, audio: Option<(f64, f64)>) -> Result<Player, String> {
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-nostdin", "-ss", &format!("{t:.3}"), "-re", "-i"]).arg(path)
        .args(["-an", "-vf", &format!("scale={w}:{h}"), "-f", "rawvideo", "-pix_fmt", "bgra", "-"])
        .stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = c.spawn().map_err(|e| format!("ffmpeg não encontrado: {e}"))?;
    // `audio` = (duração a tocar, volume 0..1.5); processo próprio, no mesmo ritmo (-re).
    let audio = audio.and_then(|(d, vol)| Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-re", "-ss", &format!("{t:.3}"), "-t", &format!("{d:.3}"), "-i"]).arg(path)
        .args(["-vn", "-map", "0:a:0", "-af", &format!("volume={vol:.2}"), "-f", audio_out(), "-buffer_duration", "100", "default"])
        .stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok());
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
