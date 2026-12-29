//! Uso real da GPU e da CPU por um processo (ffmpeg), lido do kernel: /proc/<pid>/fdinfo (DRM) e /proc/<pid>/stat.
//! Monitores de sistema costumam mostrar só o motor gráfico (gfx); a codificação roda no motor de vídeo (enc/dec).
use std::{collections::{HashMap, HashSet}, fs, process::Command, time::Instant};

pub struct Meter { pid: u32, t: Instant, eng: HashMap<String, u64>, cpu: u64, nvidia: bool }

fn engines(pid: u32) -> HashMap<String, u64> {
    let (mut seen, mut m) = (HashSet::new(), HashMap::new());
    for e in fs::read_dir(format!("/proc/{pid}/fdinfo")).into_iter().flatten().flatten() {
        let Ok(t) = fs::read_to_string(e.path()) else { continue };
        if !t.contains("drm-driver") { continue }
        let key = |k: &str| t.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(':')).unwrap_or("").trim().to_string();
        if !seen.insert((key("drm-pdev"), key("drm-client-id"))) { continue } // o mesmo cliente aparece em vários fds
        for l in t.lines().filter_map(|l| l.strip_prefix("drm-engine-")).filter(|l| !l.starts_with("capacity")) {
            if let Some((n, v)) = l.split_once(':') {
                *m.entry(n.trim().to_string()).or_insert(0) += v.split_whitespace().next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
            }
        }
    }
    m
}

fn cpu_ticks(pid: u32) -> u64 {
    let s = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let f: Vec<&str> = s.rsplit_once(')').map(|(_, r)| r.split_whitespace().collect()).unwrap_or_default();
    f.get(11).zip(f.get(12)).map(|(a, b)| a.parse::<u64>().unwrap_or(0) + b.parse::<u64>().unwrap_or(0)).unwrap_or(0)
}

fn label(engine: &str) -> &'static str {
    match engine.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_') {
        "enc" | "video" => "codificação", "dec" => "decodificação", "gfx" | "render" => "gráficos",
        "compute" => "compute", "dma" | "copy" => "cópia", "jpeg" => "jpeg", _ => "outro",
    }
}

impl Meter {
    pub fn new(pid: u32, nvidia: bool) -> Self { Meter { pid, t: Instant::now(), eng: engines(pid), cpu: cpu_ticks(pid), nvidia } }

    /// Texto "GPU: codificação 98% · decodificação 31% · CPU 24%" desde a última amostra (None se foi há pouco).
    pub fn sample(&mut self) -> Option<String> {
        let dt = self.t.elapsed().as_secs_f64();
        if dt < 0.8 { return None }
        let (eng, cpu) = (engines(self.pid), cpu_ticks(self.pid));
        let mut by: Vec<(&str, f64)> = vec![];
        for (k, v) in &eng {
            let pct = v.saturating_sub(*self.eng.get(k).unwrap_or(v)) as f64 / (dt * 1e9) * 100.0;
            if pct < 1.0 { continue }
            let l = label(k);
            match by.iter_mut().find(|(n, _)| *n == l) { Some(x) => x.1 += pct, None => by.push((l, pct)) }
        }
        by.sort_by(|a, b| a.0.cmp(b.0));
        let gpu = if !by.is_empty() { by.iter().map(|(n, p)| format!("{n} {:.0}%", p.min(100.0))).collect::<Vec<_>>().join(" · ") }
            else if self.nvidia { nvidia_smi().unwrap_or_else(|| "sem atividade".into()) }
            else if eng.is_empty() { "não usada".into() } else { "ociosa".into() };
        let cores = cpu.saturating_sub(self.cpu) as f64 / (dt * 100.0) * 100.0; // 100% = 1 núcleo
        (self.t, self.eng, self.cpu) = (Instant::now(), eng, cpu);
        Some(format!("GPU: {gpu} · CPU: {cores:.0}%"))
    }
}

fn nvidia_smi() -> Option<String> {
    let o = Command::new("nvidia-smi").args(["--query-gpu=utilization.encoder,utilization.decoder", "--format=csv,noheader,nounits"]).output().ok()?;
    let s = String::from_utf8_lossy(&o.stdout);
    let (e, d) = s.lines().next()?.split_once(',')?;
    Some(format!("codificação {}% · decodificação {}%", e.trim(), d.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Stdio, time::Duration};

    fn spawn(args: &[&str]) -> std::process::Child {
        Command::new("ffmpeg").args(["-v", "error", "-nostdin"]).args(args).args(["-f", "null", "-"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
    }

    #[test]
    fn mede_cpu_e_diz_que_gpu_nao_foi_usada() {
        let mut c = spawn(&["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=60:d=30", "-c:v", "libx264", "-preset", "slow"]);
        let mut m = Meter::new(c.id(), false);
        std::thread::sleep(Duration::from_millis(1100));
        let r = m.sample();
        let _ = c.kill();
        let r = r.expect("amostra após 1 s");
        assert!(r.contains("GPU: não usada") && r.contains("CPU:"), "{r}");
        assert!(!r.contains("CPU: 0%"), "o x264 tem que gastar CPU: {r}");
    }

    #[test]
    fn mede_o_motor_de_video_da_gpu_no_vaapi() {
        let g = crate::gpu::detect();
        let Some(node) = g.h264.node.clone().filter(|_| g.h264.backend == crate::gpu::Backend::Vaapi) else { return eprintln!("sem VAAPI: teste ignorado") };
        let dev = format!("vaapi=va:{node}");
        let mut c = spawn(&["-init_hw_device", &dev, "-filter_hw_device", "va", "-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=60:d=60", "-vf", "format=nv12,hwupload", "-c:v", "h264_vaapi", "-qp", "22"]);
        std::thread::sleep(Duration::from_millis(500));
        let mut m = Meter::new(c.id(), false);
        std::thread::sleep(Duration::from_millis(1200));
        let r = m.sample();
        let _ = c.kill();
        let r = r.expect("amostra após 1 s");
        eprintln!("{r}");
        assert!(r.contains("codificação"), "o motor de codificação da GPU devia aparecer: {r}");
    }
}
