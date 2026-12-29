//! Edições além do corte: recortar, girar, espelhar, resolução, volume, velocidade,
//! repetir, estabilizar, imagem, texto e remover logo. Tudo vira um filtro do ffmpeg.
use std::path::PathBuf;

/// Retângulo normalizado (0..1) sobre o quadro exibido.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

impl Rect {
    pub fn from_points(a: (f32, f32), b: (f32, f32)) -> Rect {
        Rect { x: a.0.min(b.0), y: a.1.min(b.1), w: (a.0 - b.0).abs(), h: (a.1 - b.1).abs() }
    }
    /// Maior retângulo centralizado com a proporção `ratio` (largura/altura) num quadro `fw`×`fh`.
    pub fn with_ratio(ratio: f32, fw: u32, fh: u32) -> Rect {
        let fr = fw as f32 / fh as f32;
        if ratio >= fr { let h = fr / ratio; Rect { x: 0.0, y: (1.0 - h) / 2.0, w: 1.0, h } }
        else { let w = ratio / fr; Rect { x: (1.0 - w) / 2.0, y: 0.0, w, h: 1.0 } }
    }
}

#[derive(Clone)]
pub struct ImageOv { pub path: PathBuf, pub cx: f32, pub cy: f32, pub scale: f32 }

#[derive(Clone)]
pub struct TextOv {
    pub text: String, pub cx: f32, pub cy: f32,
    pub size: f32, // fração da altura do quadro
    pub bold: bool, pub italic: bool,
    pub align: u8, // 0 esquerda, 1 centro, 2 direita (âncora no ponto)
    pub color: u32,
}

#[derive(Clone)]
pub struct Edit {
    pub rot: u8, // quartos de volta no sentido horário
    pub flip_h: bool, pub flip_v: bool,
    pub crop: Option<Rect>,
    pub res: Option<u32>, // altura de saída
    pub volume: u32,      // %
    pub speed: f32,
    pub repeat: u32,
    pub stab: Option<u32>, // 1..10
    pub delogo: Vec<Rect>,
    pub image: Option<ImageOv>,
    pub text: Option<TextOv>,
}

impl Default for Edit {
    fn default() -> Self {
        Edit { rot: 0, flip_h: false, flip_v: false, crop: None, res: None, volume: 100, speed: 1.0, repeat: 1,
               stab: None, delogo: vec![], image: None, text: None }
    }
}

pub struct Graph { pub extra: Vec<PathBuf>, pub filter: String }

pub enum Target<'a> {
    /// `crop`=false mostra o quadro inteiro (para desenhar o retângulo de corte).
    Preview { crop: bool, scale: &'a str },
    Export { tail: &'a str },
}

fn even(x: f32) -> u32 { (((x / 2.0).round() as u32).max(1)) * 2 }

impl Edit {
    pub fn is_default(&self) -> bool {
        let d = Edit::default();
        self.rot == 0 && !self.flip_h && !self.flip_v && self.crop.is_none() && self.res.is_none() && self.volume == d.volume
            && self.speed == 1.0 && self.repeat == 1 && self.stab.is_none() && self.delogo.is_empty()
            && self.image.is_none() && self.text.as_ref().is_none_or(|t| t.text.is_empty())
    }

    /// Algum efeito que obriga a filtrar (e portanto decodificar) o vídeo.
    pub fn has_video_fx(&self) -> bool {
        self.rot != 0 || self.flip_h || self.flip_v || self.crop.is_some() || self.res.is_some() || self.speed != 1.0
            || self.stab.is_some() || !self.delogo.is_empty() || self.image.is_some() || self.text.as_ref().is_some_and(|t| !t.text.is_empty())
    }

    /// Dimensões do quadro depois de girar e recortar.
    pub fn frame_dims(&self, src: (u32, u32), with_crop: bool) -> (u32, u32) {
        let (mut w, mut h) = src;
        if self.rot % 2 == 1 { std::mem::swap(&mut w, &mut h) }
        if let (true, Some(c)) = (with_crop, self.crop) { w = even(w as f32 * c.w); h = even(h as f32 * c.h) }
        (w, h)
    }

    /// Dimensões finais da exportação (com a resolução escolhida).
    pub fn out_dims(&self, src: (u32, u32)) -> (u32, u32) {
        let (w, h) = self.frame_dims(src, true);
        match self.res { Some(rh) if rh < h => (even(w as f32 * rh as f32 / h as f32), rh), _ => (w, h) }
    }

    pub fn audio_filter(&self) -> Option<String> {
        let mut f = vec![];
        if self.volume != 100 { f.push(format!("volume={:.2}", self.volume as f32 / 100.0)) }
        let mut s = self.speed;
        while s > 2.0 { f.push("atempo=2.0".into()); s /= 2.0 }
        while s < 0.5 { f.push("atempo=0.5".into()); s *= 2.0 }
        if self.speed != 1.0 { f.push(format!("atempo={s:.4}")) }
        (!f.is_empty()).then(|| f.join(","))
    }

    pub fn graph(&self, src: (u32, u32), t: Target) -> Option<Graph> {
        let export = matches!(t, Target::Export { .. });
        let (mut w, mut h) = src;
        let mut a: Vec<String> = vec![];
        if export {
            if self.speed != 1.0 { a.push(format!("setpts=PTS/{}", self.speed)) }
            if let Some(l) = self.stab { let r = (l * 6).min(64); a.push(format!("deshake=rx={r}:ry={r}")) }
        }
        match self.rot {
            1 => { a.push("transpose=1".into()); std::mem::swap(&mut w, &mut h) }
            2 => a.push("hflip,vflip".into()),
            3 => { a.push("transpose=2".into()); std::mem::swap(&mut w, &mut h) }
            _ => {}
        }
        if self.flip_h { a.push("hflip".into()) }
        if self.flip_v { a.push("vflip".into()) }
        let with_crop = match t { Target::Preview { crop, .. } => crop, _ => true };
        if let (true, Some(c)) = (with_crop, self.crop) {
            let (cw, ch) = (even(w as f32 * c.w), even(h as f32 * c.h));
            let (cx, cy) = (((w as f32 * c.x).round() as u32).min(w.saturating_sub(cw)), ((h as f32 * c.y).round() as u32).min(h.saturating_sub(ch)));
            a.push(format!("crop=w={cw}:h={ch}:x={cx}:y={cy}"));
            (w, h) = (cw.min(w), ch.min(h));
        }
        for r in &self.delogo {
            let (x, y) = (((w as f32 * r.x) as u32).max(1), ((h as f32 * r.y) as u32).max(1));
            let (rw, rh) = (((w as f32 * r.w) as u32).min(w.saturating_sub(x + 1)), ((h as f32 * r.h) as u32).min(h.saturating_sub(y + 1)));
            if rw >= 4 && rh >= 4 { a.push(format!("delogo=x={x}:y={y}:w={rw}:h={rh}")) }
        }
        let mut s = format!("[0:v]{}[m0]", if a.is_empty() { "null".into() } else { a.join(",") });
        let mut last = "m0";
        let mut extra = vec![];
        if let Some(im) = &self.image {
            let ww = even(im.scale * w as f32);
            s += &format!(";[1:v]scale={ww}:-2[wm];[m0][wm]overlay=x='W*{:.4}-w/2':y='H*{:.4}-h/2'[m1]", im.cx, im.cy);
            extra.push(im.path.clone());
            last = "m1";
        }
        let mut b: Vec<String> = vec![];
        if let Some(tx) = self.text.as_ref().filter(|t| !t.text.is_empty()) {
            // o texto vai por arquivo: dispensa escapar caracteres do filtro
            let file = std::env::temp_dir().join(format!("cortador-texto-{}.txt", std::process::id()));
            if std::fs::write(&file, &tx.text).is_ok() {
                let font = format!("Sans{}{}", if tx.bold { "\\:bold" } else { "" }, if tx.italic { "\\:italic" } else { "" });
                let anchor = ["0", "text_w/2", "text_w"][tx.align.min(2) as usize];
                b.push(format!(
                    "drawtext=textfile='{}':expansion=none:font='{font}':fontsize={}:fontcolor=0x{:06x}:x='w*{:.4}-{anchor}':y='h*{:.4}-text_h/2'",
                    file.display(), ((tx.size * h as f32).round() as u32).max(8), tx.color, tx.cx, tx.cy));
            }
        }
        match t {
            Target::Export { tail } => {
                if let Some(rh) = self.res.filter(|rh| *rh < h) { b.push(format!("scale=-2:{rh}")) }
                if !tail.is_empty() { b.push(tail.into()) }
            }
            Target::Preview { scale, .. } => b.push(format!("scale={scale}")),
        }
        if export && a.is_empty() && extra.is_empty() && b.is_empty() { return None }
        s += &format!(";[{last}]{}[v]", if b.is_empty() { "null".into() } else { b.join(",") });
        Some(Graph { extra, filter: s })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grafo_cobre_todas_as_ferramentas() {
        let mut e = Edit::default();
        assert!(e.is_default() && e.graph((1280, 720), Target::Export { tail: "" }).is_none());
        e.rot = 1; e.flip_h = true; e.res = Some(360); e.speed = 4.0; e.volume = 150;
        e.crop = Some(Rect::with_ratio(1.0, 720, 1280));
        e.delogo.push(Rect { x: 0.1, y: 0.1, w: 0.2, h: 0.1 });
        let g = e.graph((1280, 720), Target::Export { tail: "format=nv12,hwupload" }).unwrap();
        assert!(g.filter.contains("transpose=1,hflip") && g.filter.contains("crop=w=720:h=720") && g.filter.contains("delogo=") && g.filter.contains("scale=-2:360"));
        assert_eq!(e.out_dims((1280, 720)), (360, 360));
        assert_eq!(e.audio_filter().unwrap(), "volume=1.50,atempo=2.0,atempo=2.0000");
    }
}
