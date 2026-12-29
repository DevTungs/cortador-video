//! Exporta o corte: um ffmpeg por trecho (GPU, com fallback) + concat quando "remover seleção".
use crate::gpu::{self, Attempt, Backend, Codec, Encoder};
use std::{
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
};

#[derive(Clone, Copy, PartialEq)]
pub enum AFmt { Mp3, M4a, Wav }
impl AFmt {
    pub fn ext(self) -> &'static str { match self { AFmt::Mp3 => "mp3", AFmt::M4a => "m4a", AFmt::Wav => "wav" } }
    fn args(self) -> Vec<String> {
        let a: &[&str] = match self {
            AFmt::Mp3 => &["-c:a", "libmp3lame", "-q:a", "2"],
            AFmt::M4a => &["-c:a", "aac", "-b:a", "192k"],
            AFmt::Wav => &["-c:a", "pcm_s16le"],
        };
        a.iter().map(|s| s.to_string()).collect()
    }
}

pub struct Job {
    pub input: PathBuf,
    pub output: PathBuf,
    pub segs: Vec<(f64, f64)>,
    pub codec: Codec,
    pub enc: Encoder,
    pub copy: bool, // sem recodificação
    pub audio: Option<AFmt>, // Some = exporta só o áudio
}

#[derive(Default)]
pub struct Prog { pub frac: f64, pub done: Option<Result<String, String>> }

fn ext(p: &Path) -> String { p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() }

fn attempts(job: &Job) -> Vec<Attempt> {
    if let Some(f) = job.audio {
        return vec![Attempt { pre: vec![], post: f.args(), label: format!("áudio {}", f.ext().to_uppercase()) }];
    }
    if job.copy {
        return vec![Attempt { pre: vec![], post: ["-c", "copy", "-avoid_negative_ts", "make_zero"].map(String::from).into(), label: "cópia direta, sem recodificar".into() }];
    }
    let mut a = gpu::attempts(&job.enc, job.codec);
    if job.enc.backend != Backend::Cpu {
        a.extend(gpu::attempts(&Encoder { backend: Backend::Cpu, node: None }, job.codec)); // último recurso
    }
    a
}

fn segment(job: &Job, a: &Attempt, s: f64, e: f64, out: &Path, report: &dyn Fn(f64)) -> Result<(), String> {
    let mut c = Command::new("ffmpeg");
    c.args(["-y", "-hide_banner", "-v", "error", "-nostdin", "-progress", "pipe:1", "-nostats"]).args(&a.pre);
    c.args(["-ss", &format!("{s:.3}")]).arg("-i").arg(&job.input);
    c.args(["-t", &format!("{:.3}", e - s)]);
    c.args(if job.audio.is_some() { vec!["-vn", "-map", "0:a:0"] } else { vec!["-map", "0:v:0", "-map", "0:a:0?"] }).args(&a.post);
    if !job.copy && job.audio.is_none() {
        c.args(["-c:a", "aac", "-b:a", "192k"]);
        if job.codec == Codec::Hevc { c.args(["-tag:v", "hvc1"]); }
    }
    if matches!(ext(out).as_str(), "mp4" | "mov") { c.args(["-movflags", "+faststart"]); }
    c.arg(out).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("ffmpeg não encontrado: {e}"))?;
    let mut err = child.stderr.take().unwrap();
    let errs = std::thread::spawn(move || { let mut s = String::new(); let _ = err.read_to_string(&mut s); s });
    for line in BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
        if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) {
            report((us / 1e6).clamp(0.0, e - s));
        }
    }
    let ok = child.wait().map(|s| s.success()).unwrap_or(false);
    let msg = errs.join().unwrap_or_default();
    if ok { Ok(()) } else { Err(msg.lines().rev().take(3).collect::<Vec<_>>().join(" | ")) }
}

/// Retorna a descrição do que foi usado (ex.: "h264_vaapi (GPU decode+encode)").
pub fn run(job: &Job, prog: &Mutex<Prog>) -> Result<String, String> {
    let total: f64 = job.segs.iter().map(|(s, e)| e - s).sum();
    let single = job.segs.len() == 1;
    let tmp = |i: usize| job.output.with_file_name(format!(".{}.parte{i}.{}", job.output.file_stem().unwrap().to_string_lossy(), ext(&job.output)));
    let (mut done, mut used, mut parts) = (0.0, String::new(), vec![]);
    let cleanup = |p: &[PathBuf]| p.iter().for_each(|f| { let _ = std::fs::remove_file(f); });
    for (i, &(s, e)) in job.segs.iter().enumerate() {
        let out = if single { job.output.clone() } else { tmp(i) };
        parts.push(out.clone());
        let mut last = String::new();
        let mut ok = false;
        for a in attempts(job) {
            let base = done;
            match segment(job, &a, s, e, &out, &|x| prog.lock().unwrap().frac = (base + x) / total * 0.98) {
                Ok(()) => { used = a.label; ok = true; break }
                Err(m) => { last = format!("{}: {m}", a.label); let _ = std::fs::remove_file(&out); }
            }
        }
        if !ok { cleanup(&parts); return Err(last) }
        done += e - s;
    }
    if !single {
        let list = job.output.with_file_name(format!(".{}.lista.txt", job.output.file_stem().unwrap().to_string_lossy()));
        let body: String = parts.iter().map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\'', "'\\''"))).collect();
        std::fs::write(&list, body).map_err(|e| e.to_string())?;
        let r = Command::new("ffmpeg").args(["-y", "-v", "error", "-nostdin", "-f", "concat", "-safe", "0", "-i"]).arg(&list)
            .args(["-c", "copy"]).args(if matches!(ext(&job.output).as_str(), "mp4" | "mov") { vec!["-movflags", "+faststart"] } else { vec![] })
            .arg(&job.output).output().map_err(|e| e.to_string());
        parts.push(list);
        cleanup(&parts);
        let r = r?;
        if !r.status.success() { return Err(String::from_utf8_lossy(&r.stderr).into_owned()) }
    }
    Ok(used)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dur(p: &Path) -> f64 {
        let o = Command::new("ffprobe").args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(p).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().parse().unwrap()
    }

    #[test]
    fn corta_mantendo_removendo_e_copiando() {
        let d = std::env::temp_dir().join(format!("cortador-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let input = d.join("in.mp4");
        assert!(Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30", "-f", "lavfi", "-i", "sine", "-t", "6", "-g", "15", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-y"]).arg(&input).status().unwrap().success());
        let g = gpu::detect();
        eprintln!("GPUs: {:?} -> {:?}", g.list, g.h264);
        let prog = Mutex::new(Prog::default());
        for (name, segs, copy, want) in [("keep", vec![(1.0, 4.0)], false, 3.0), ("remove", vec![(0.0, 2.0), (4.0, 6.0)], false, 4.0), ("copy", vec![(1.0, 4.0)], true, 3.0)] {
            let output = d.join(format!("{name}.mp4"));
            let job = Job { input: input.clone(), output: output.clone(), segs, codec: Codec::H264, enc: g.h264.clone(), copy, audio: None };
            let how = run(&job, &prog).unwrap();
            eprintln!("{name}: {how} -> {:.2}s", dur(&output));
            assert!((dur(&output) - want).abs() < 0.5, "{name}");
            if g.h264.backend != Backend::Cpu && !copy { assert!(!how.contains("CPU"), "caiu para CPU: {how}") }
        }
        assert!(std::fs::read_dir(&d).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with('.')), "sobrou arquivo temporário");
        for (f, want) in [(AFmt::Mp3, 3.0), (AFmt::M4a, 3.0), (AFmt::Wav, 3.0)] {
            let output = d.join(format!("a.{}", f.ext()));
            let job = Job { input: input.clone(), output: output.clone(), segs: vec![(1.0, 4.0)], codec: Codec::H264, enc: g.h264.clone(), copy: false, audio: Some(f) };
            run(&job, &prog).unwrap();
            assert!((dur(&output) - want).abs() < 0.3, "{}", f.ext());
        }
        let rem = d.join("rem.mp3");
        let job = Job { input: input.clone(), output: rem.clone(), segs: vec![(0.0, 2.0), (4.0, 6.0)], codec: Codec::H264, enc: g.h264.clone(), copy: false, audio: Some(AFmt::Mp3) };
        run(&job, &prog).unwrap();
        assert!((dur(&rem) - 4.0).abs() < 0.3, "mp3 remover");
        let _ = std::fs::remove_dir_all(&d);
    }
}
