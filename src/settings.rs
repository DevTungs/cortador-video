//! Preferências do app, guardadas em ~/.config/cortador-video/config (linhas chave=valor).
use crate::gpu::Backend;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq)]
pub enum PQ { High, Med, Low }

impl PQ {
    pub fn key(self) -> &'static str { match self { PQ::High => "alta", PQ::Med => "media", PQ::Low => "baixa" } }
    /// Filtro `scale` do preview. Alta = resolução original do arquivo; as outras nunca ampliam.
    pub fn scale(self) -> &'static str {
        match self { PQ::High => "iw:ih", PQ::Med => "-2:'min(ih,720)':flags=lanczos", PQ::Low => "-2:'min(ih,360)':flags=lanczos" }
    }
}

#[derive(Clone, Copy)]
pub struct Settings {
    pub enc: Option<Backend>, // None = automático
    pub pq: PQ,
    pub fallback_cpu: bool,   // se o encoder escolhido falhar, termina na CPU (avisando)
}

impl Default for Settings { fn default() -> Self { Settings { enc: None, pq: PQ::Med, fallback_cpu: true } } }

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("cortador-video").join("config"))
}

pub fn parse(t: &str) -> Settings {
    let mut s = Settings::default();
    for (k, v) in t.lines().filter_map(|l| l.split_once('=')) {
        match (k.trim(), v.trim()) {
            ("encoder", v) => s.enc = Backend::from_key(v),
            ("preview", "alta") => s.pq = PQ::High, ("preview", "media") => s.pq = PQ::Med, ("preview", "baixa") => s.pq = PQ::Low,
            ("fallback_cpu", v) => s.fallback_cpu = v == "1",
            _ => {}
        }
    }
    s
}

pub fn render(s: &Settings) -> String {
    format!("encoder={}\npreview={}\nfallback_cpu={}\n", s.enc.map_or("auto", |b| b.key()), s.pq.key(), s.fallback_cpu as u8)
}

pub fn load() -> Settings { path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default() }

pub fn save(s: &Settings) {
    if let Some(p) = path() {
        if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); }
        let _ = std::fs::write(p, render(s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ida_e_volta() {
        let s = Settings { enc: Some(Backend::Vulkan), pq: PQ::High, fallback_cpu: false };
        let r = parse(&render(&s));
        assert!(r.enc == Some(Backend::Vulkan) && r.pq == PQ::High && !r.fallback_cpu);
        assert!(parse("lixo\nencoder=auto").enc.is_none());
    }
}
