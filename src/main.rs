mod edit;
mod export;
mod gpu;
mod icons;
mod media;
mod scan;
mod settings;
mod usage;

use edit::{Edit, ImageOv, Rect, Target, TextOv};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, ElementId, ExternalPaths, FocusHandle, Focusable, ImageSource, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PathPromptOptions, Pixels, Render, RenderImage, ScrollEvent,
    ClipboardItem, SharedString, Stateful, Window, WindowBounds, WindowOptions, canvas, div, img, prelude::*, px, rgb, size, svg,
};
use gpu::{Backend, Codec, Gpus, enc_name};
use settings::{PQ, Settings};
use media::{Media, Player};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const PAD: f32 = 20.0;
const THUMBS: usize = 14;
const BG: u32 = 0x0e1726;
const PANEL: u32 = 0x1a2740;
const PANEL2: u32 = 0x24344f;
const ACCENT: u32 = 0x22d3ee;
const MUTED: u32 = 0x94a3b8;

#[derive(Clone, Copy, PartialEq)]
enum Drag { Start, End, Seek }
#[derive(Clone, Copy, PartialEq)]
enum Field { Start, End, Pos }
#[derive(Clone, Copy, PartialEq)]
enum Mode { Keep, Remove }
#[derive(Clone, Copy, PartialEq)]
enum Fmt { Mp4, Mkv, Mov }
impl Fmt {
    fn ext(self) -> &'static str { match self { Fmt::Mp4 => "mp4", Fmt::Mkv => "mkv", Fmt::Mov => "mov" } }
}
#[derive(Clone, Copy, PartialEq)]
enum Tool { Trim, Crop, Rotate, Flip, Res, Volume, Speed, Repeat, Stab, Image, Text, Delogo }

const TOOLS: [(Tool, &str, &str); 12] = [
    (Tool::Trim, "trim", "Aparar"), (Tool::Crop, "crop", "Recortar"), (Tool::Rotate, "rot_r", "Girar"), (Tool::Flip, "flip_h", "Espelhar"),
    (Tool::Res, "res", "Resolução"), (Tool::Volume, "vol", "Volume"), (Tool::Speed, "speed", "Velocidade"), (Tool::Repeat, "repeat", "Repetir"),
    (Tool::Stab, "stab", "Estabilizar"), (Tool::Image, "image", "Imagem"), (Tool::Text, "text", "Texto"), (Tool::Delogo, "delogo", "Remover logo"),
];

/// Arrasto sobre o preview (coordenadas normalizadas 0..1).
#[derive(Clone, Copy)]
enum PDrag { Crop((f32, f32)), Delogo((f32, f32)), Move }

struct Playing { player: Player, t0: f64, limit: f64, fps: f64, ver: u64 }

struct Cutter {
    gpus: Option<Arc<Gpus>>,
    media: Option<Arc<Media>>,
    start: f64,
    end: f64,
    pos: f64,
    mode: Mode,
    fmt: Fmt,
    codec: Codec,
    copy: bool,
    muted: bool,
    cfg: Settings,
    zoom: f64, // zoom da linha do tempo (1 = vídeo inteiro)
    off: f64,  // início (s) da janela visível da linha do tempo
    thumb_ver: u64,
    field: Option<(Field, String)>, // campo de tempo em edição
    audio_only: bool,
    afmt: export::AFmt,
    edit: Edit,
    tool: Tool,
    settings: bool,
    scan: Option<Vec<scan::Check>>,
    scanning: bool,
    editing_text: bool,
    crop_ratio: Option<f32>,
    pdrag: Option<PDrag>,
    drawing: Option<Rect>,
    pv: (u32, u32),
    view: Rc<Cell<Bounds<Pixels>>>,
    frame: Option<Arc<RenderImage>>,
    thumbs: Vec<Option<Arc<RenderImage>>>,
    drag: Option<Drag>,
    playing: Option<Playing>,
    play_ver: u64,
    load_ver: u64,
    inflight: bool,
    pending: bool,
    export: Option<Arc<Mutex<export::Prog>>>,
    status: SharedString,
    focus: FocusHandle,
}

/// mm:ss.mmm (hh:mm:ss.mmm a partir de 1 h)
fn fmt_t(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    let (h, m, s, ms) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    if h > 0 { format!("{h}:{m:02}:{s:02}.{ms:03}") } else { format!("{m:02}:{s:02}.{ms:03}") }
}

/// Rótulo da régua: sem frações quando o passo é de 1 s ou mais.
fn fmt_tick(t: f64, step: f64) -> String {
    let f = fmt_t(t);
    if step >= 1.0 { f[..f.len() - 4].to_string() } else if step >= 0.1 { f[..f.len() - 2].to_string() } else { f }
}

/// "90", "1:30", "1:02:03.5", "1,5" -> segundos.
fn parse_t(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    if s.is_empty() || s.matches(':').count() > 2 { return None }
    s.split(':').try_fold(0.0, |acc, p| p.parse::<f64>().ok().filter(|v| *v >= 0.0).map(|v| acc * 60.0 + v))
}

fn icon(name: &'static str, sz: f32, color: u32) -> gpui::Svg {
    svg().path(format!("icons/{name}.svg")).size(px(sz)).flex_none().text_color(rgb(color))
}

fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    div().id(id).px_3().h(px(32.0)).flex().items_center().rounded_md().cursor_pointer().text_sm().whitespace_nowrap()
        .bg(rgb(if on { ACCENT } else { PANEL })).text_color(rgb(if on { 0x04222a } else { 0xe6edf7 }))
        .hover(|s| s.opacity(0.85)).child(label.into())
}

/// Botão com ícone (e rótulo opcional).
fn ibtn(id: impl Into<ElementId>, ic: &'static str, label: &str, on: bool) -> Stateful<Div> {
    let (bg, fg) = if on { (ACCENT, 0x04222a) } else { (PANEL, 0xe6edf7) };
    let d = div().id(id).h(px(36.0)).min_w(px(36.0)).px_2().flex().items_center().justify_center().gap_2().rounded_md()
        .cursor_pointer().bg(rgb(bg)).text_color(rgb(fg)).text_sm().whitespace_nowrap().hover(|s| s.opacity(0.85)).child(icon(ic, 18.0, fg));
    if label.is_empty() { d } else { d.child(label.to_string()) }
}

fn label(t: impl Into<SharedString>) -> Div { div().text_xs().text_color(rgb(MUTED)).whitespace_nowrap().child(t.into()) }

impl Cutter {
    fn new(cx: &mut Context<Self>, arg: Option<PathBuf>) -> Self {
        let this = Self {
            gpus: None, media: None, start: 0.0, end: 0.0, pos: 0.0, mode: Mode::Keep, fmt: Fmt::Mp4, codec: Codec::H264,
            copy: false, muted: false, cfg: settings::load(), zoom: 1.0, off: 0.0, thumb_ver: 0, field: None, audio_only: false, afmt: export::AFmt::Mp3, edit: Edit::default(), tool: Tool::Trim,
            settings: false, scan: None, scanning: false, editing_text: false, crop_ratio: None, pdrag: None, drawing: None, pv: (640, 360),
            view: Rc::new(Cell::new(Bounds::default())), frame: None, thumbs: vec![], drag: None, playing: None, play_ver: 0,
            load_ver: 0, inflight: false, pending: false, export: None, status: "Detectando GPU…".into(), focus: cx.focus_handle(),
        };
        cx.spawn(async move |this, cx| {
            let g = cx.background_executor().spawn(async { gpu::detect() }).await;
            this.update(cx, |this, cx| {
                if this.media.is_none() { this.status = "Abra um vídeo (botão, ou arraste o arquivo para cá).".into(); }
                this.gpus = Some(Arc::new(g));
                cx.notify();
            }).ok();
        }).detach();
        if let Some(p) = arg { cx.spawn(async move |this, cx| { this.update(cx, |this, cx| this.load(p, cx)).ok(); }).detach(); }
        this
    }

    fn open_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            match rx.await {
                Ok(Ok(Some(mut v))) if !v.is_empty() => { let p = v.remove(0); this.update(cx, |this, cx| this.load(p, cx)).ok(); }
                Ok(Err(e)) => { this.update(cx, |this, cx| { this.status = format!("Não abriu o seletor de arquivos: {e}").into(); cx.notify() }).ok(); }
                _ => {}
            }
        }).detach();
    }

    fn pick_image(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(mut v))) = rx.await {
                if let Some(path) = v.pop() {
                    this.update(cx, |this, cx| {
                        this.edit.image = Some(ImageOv { path, cx: 0.85, cy: 0.15, scale: 0.2 });
                        this.edited(cx);
                    }).ok();
                }
            }
        }).detach();
    }

    fn load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.stop_play();
        self.load_ver += 1;
        let ver = self.load_ver;
        self.media = None;
        self.edit = Edit::default();
        self.tool = Tool::Trim;
        self.thumbs = vec![None; THUMBS];
        self.status = "Carregando…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let m = cx.background_executor().spawn(async move { media::probe(&p) }).await;
            let m = match m {
                Ok(m) => Arc::new(m),
                Err(e) => { this.update(cx, |this, cx| { this.status = format!("Erro: {e}").into(); cx.notify() }).ok(); return }
            };
            let ok = this.update(cx, |this, cx| {
                if this.load_ver != ver { return false }
                this.start = 0.0; this.end = m.dur; this.pos = 0.0; this.zoom = 1.0; this.off = 0.0; this.field = None;
                this.media = Some(m.clone());
                this.status = path.file_name().unwrap_or_default().to_string_lossy().into_owned().into();
                this.request_frame(cx);
                cx.notify();
                true
            }).unwrap_or(false);
            if ok { this.update(cx, |this, cx| this.reload_thumbs(0, cx)).ok(); }
        }).detach();
    }

    fn set_frame(&mut self, w: u32, h: u32, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if let Some(new) = media::to_image(w, h, bytes) {
            if let Some(old) = self.frame.replace(new) { cx.drop_image(old, None) }
        }
    }

    fn graph(&self, m: &Media, scale: &str) -> Option<edit::Graph> {
        self.edit.graph((m.src_w, m.src_h), Target::Preview { crop: self.tool != Tool::Crop, scale })
    }

    /// Mostra o quadro de `self.pos` com as edições (uma extração por vez; a mais recente vence).
    fn request_frame(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.media.clone() else { return };
        if self.inflight { self.pending = true; return }
        let Some(g) = self.graph(&m, self.cfg.pq.scale()) else { return };
        self.inflight = true;
        let (t, ver) = (self.pos, self.load_ver);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { media::grab(&m.path, t, &g) }).await;
            this.update(cx, |this, cx| {
                this.inflight = false;
                if this.load_ver != ver { return }
                if let (Some((w, h, b)), None) = (r, &this.playing) { this.pv = (w, h); this.set_frame(w, h, b, cx) }
                if std::mem::take(&mut this.pending) { this.request_frame(cx) }
                cx.notify();
            }).ok();
        }).detach();
    }

    /// Algo da edição mudou: atualiza o preview (reinicia a reprodução, se estiver tocando).
    fn edited(&mut self, cx: &mut Context<Self>) {
        if self.playing.is_some() { self.stop_play(); self.toggle_play(cx) } else { self.request_frame(cx) }
        cx.notify();
    }

    fn seek(&mut self, t: f64, cx: &mut Context<Self>) {
        let Some(dur) = self.media.as_ref().map(|m| m.dur) else { return };
        self.stop_play();
        self.pos = t.clamp(0.0, dur);
        self.reveal(self.pos, cx);
        self.request_frame(cx);
        cx.notify();
    }

    /// Janela visível da linha do tempo: duração em segundos.
    fn span(&self) -> f64 { self.media.as_ref().map_or(1.0, |m| m.dur / self.zoom) }

    fn clamp_view(&mut self) {
        let max = self.media.as_ref().map_or(0.0, |m| m.dur) - self.span();
        self.off = self.off.clamp(0.0, max.max(0.0));
    }

    /// Rola a linha do tempo se `t` saiu da janela visível.
    fn reveal(&mut self, t: f64, cx: &mut Context<Self>) {
        if t < self.off || t > self.off + self.span() {
            self.off = t - self.span() / 2.0;
            self.clamp_view();
            self.reload_thumbs(200, cx);
        }
    }

    fn zoom_by(&mut self, factor: f64, anchor: f64, cx: &mut Context<Self>) {
        let Some((dur, fps)) = self.media.as_ref().map(|m| (m.dur, m.fps)) else { return };
        let frac = ((anchor - self.off) / self.span()).clamp(0.0, 1.0);
        self.zoom = (self.zoom * factor).clamp(1.0, (dur * fps / 24.0).max(1.0)); // no máx. ~24 quadros na tela
        self.off = anchor - frac * self.span();
        self.clamp_view();
        self.reload_thumbs(250, cx);
        cx.notify();
    }

    fn zoom_selection(&mut self, cx: &mut Context<Self>) {
        let Some((dur, fps)) = self.media.as_ref().map(|m| (m.dur, m.fps)) else { return };
        let len = (self.end - self.start).max(1.0 / fps);
        self.zoom = (dur / (len * 1.1)).clamp(1.0, (dur * fps / 24.0).max(1.0));
        self.off = self.start - len * 0.05;
        self.clamp_view();
        self.reload_thumbs(0, cx);
        cx.notify();
    }

    fn fit(&mut self, cx: &mut Context<Self>) { self.zoom = 1.0; self.off = 0.0; self.reload_thumbs(0, cx); cx.notify() }

    /// Recarrega as miniaturas da janela visível (`delay_ms` junta várias rodadas de zoom numa só).
    fn reload_thumbs(&mut self, delay_ms: u64, cx: &mut Context<Self>) {
        let Some(m) = self.media.clone() else { return };
        self.thumb_ver += 1;
        let ver = self.thumb_ver;
        for i in std::mem::replace(&mut self.thumbs, vec![None; THUMBS]).into_iter().flatten() { cx.drop_image(i, None) }
        let (off, span) = (self.off, self.span());
        cx.spawn(async move |this, cx| {
            if delay_ms > 0 { cx.background_executor().timer(Duration::from_millis(delay_ms)).await; }
            for i in 0..THUMBS {
                let (m2, t) = (m.clone(), off + span * (i as f64 + 0.5) / THUMBS as f64);
                if this.update(cx, |this, _| this.thumb_ver != ver).unwrap_or(true) { return }
                let bytes = cx.background_executor().spawn(async move { media::thumb(&m2.path, t, 192, 108) }).await;
                let alive = this.update(cx, |this, cx| {
                    if this.thumb_ver != ver { return false }
                    this.thumbs[i] = bytes.and_then(|b| media::to_image(192, 108, b));
                    cx.notify();
                    true
                }).unwrap_or(false);
                if !alive { return }
            }
        }).detach();
    }

    fn set_tool(&mut self, t: Tool, cx: &mut Context<Self>) {
        self.tool = t;
        self.editing_text = false;
        if t == Tool::Text && self.edit.text.is_none() {
            self.edit.text = Some(TextOv { text: String::new(), cx: 0.5, cy: 0.85, size: 0.08, bold: false, italic: false, align: 1, color: 0xffffff });
        }
        self.edited(cx); // o recorte muda o quadro exibido (inteiro enquanto se edita)
    }

    fn set_volume(&mut self, v: u32, muted: bool, cx: &mut Context<Self>) {
        self.edit.volume = v.min(300);
        self.muted = muted;
        if self.playing.is_some() { self.stop_play(); self.toggle_play(cx) }
        cx.notify();
    }

    fn stop_play(&mut self) {
        self.play_ver += 1;
        if let Some(p) = self.playing.take() { p.player.kill() }
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.playing.is_some() { self.stop_play(); cx.notify(); return }
        let Some(m) = self.media.clone() else { return };
        let keep = self.mode == Mode::Keep;
        let limit = if keep { self.end } else { m.dur };
        let mut t0 = self.pos;
        if (keep && (t0 < self.start || t0 >= self.end - 0.05)) || t0 >= m.dur - 0.05 { t0 = if keep { self.start } else { 0.0 } }
        let Some(g) = self.graph(&m, &format!("{}:{}", self.pv.0, self.pv.1)) else { return };
        let audio = (m.has_audio && !self.muted && self.edit.volume > 0).then(|| (limit - t0, format!("volume={:.2}", self.edit.volume as f32 / 100.0)));
        match media::play(&m.path, t0, self.pv.0, self.pv.1, &g, audio) {
            Err(e) => self.status = e.into(),
            Ok(player) => {
                self.play_ver += 1;
                let ver = self.play_ver;
                self.pos = t0;
                self.playing = Some(Playing { player, t0, limit, fps: m.fps, ver });
                cx.spawn(async move |this, cx| loop {
                    cx.background_executor().timer(Duration::from_millis(33)).await;
                    if !this.update(cx, |this, cx| this.tick(ver, cx)).unwrap_or(false) { break }
                }).detach();
            }
        }
        cx.notify();
    }

    fn tick(&mut self, ver: u64, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.playing.as_ref().filter(|p| p.ver == ver) else { return false };
        let (frame, t, limit, done) = (p.player.take_frame(), p.t0 + p.player.count() as f64 / p.fps, p.limit, p.player.done());
        if let Some(b) = frame { let (w, h) = self.pv; self.set_frame(w, h, b, cx) }
        self.pos = t.min(limit);
        if self.zoom > 1.0 && self.pos > self.off + self.span() { self.reveal(self.pos, cx) }
        if t >= limit || done { self.stop_play() }
        cx.notify();
        self.playing.is_some()
    }

    fn timeline_t(&self, x: f32, window: &Window) -> f64 {
        let w = f32::from(window.viewport_size().width) - 2.0 * PAD;
        self.off + ((x - PAD) / w).clamp(0.0, 1.0) as f64 * self.span()
    }

    /// Arrasta início/fim/cursor; sempre encaixa num quadro e mantém ao menos 1 quadro de seleção.
    fn apply_drag(&mut self, d: Drag, t: f64, cx: &mut Context<Self>) {
        let Some((dur, fps)) = self.media.as_ref().map(|m| (m.dur, m.fps)) else { return };
        let (fr, t) = (1.0 / fps, ((t * fps).round() / fps).clamp(0.0, dur));
        match d {
            Drag::Start => { self.start = t.min(self.end - fr).max(0.0); self.seek(self.start, cx) }
            Drag::End => { self.end = t.max(self.start + fr).min(dur); self.seek(self.end, cx) }
            Drag::Seek => self.seek(t, cx),
        }
    }

    /// Move o cursor `delta` segundos (encaixado em quadro).
    fn move_pos(&mut self, delta: f64, cx: &mut Context<Self>) { self.apply_drag(Drag::Seek, self.pos + delta, cx) }

    /// Marca início/fim no cursor; se cruzar o outro lado, empurra o outro para a borda do vídeo.
    fn mark(&mut self, d: Drag, cx: &mut Context<Self>) {
        let Some((dur, fps)) = self.media.as_ref().map(|m| (m.dur, m.fps)) else { return };
        let fr = 1.0 / fps;
        match d {
            Drag::Start if self.pos >= self.end - fr => self.end = dur,
            Drag::End if self.pos <= self.start + fr => self.start = 0.0,
            _ => {}
        }
        self.apply_drag(d, self.pos, cx);
    }

    fn commit_field(&mut self, cx: &mut Context<Self>) {
        let Some((f, buf)) = self.field.take() else { return };
        if buf.is_empty() { cx.notify(); return }
        match parse_t(&buf) {
            Some(t) => match f { Field::Start => self.apply_drag(Drag::Start, t, cx), Field::End => self.apply_drag(Drag::End, t, cx), Field::Pos => self.apply_drag(Drag::Seek, t, cx) },
            None => { self.status = format!("Tempo inválido: \"{buf}\" (use 90, 1:30 ou 1:02:03.5)").into(); cx.notify() }
        }
    }

    /// Área que o quadro ocupa na janela (x, y, w, h), com a mesma proporção do preview.
    fn content_rect(&self) -> (f32, f32, f32, f32) {
        let b = self.view.get();
        let (bx, by, bw, bh) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
        let ar = self.pv.0 as f32 / self.pv.1.max(1) as f32;
        let (w, h) = if bw / bh.max(1.0) > ar { (bh * ar, bh) } else { (bw, bw / ar) };
        (bx + (bw - w) / 2.0, by + (bh - h) / 2.0, w.max(1.0), h.max(1.0))
    }

    fn norm(&self, p: gpui::Point<Pixels>) -> (f32, f32) {
        let (x, y, w, h) = self.content_rect();
        (((f32::from(p.x) - x) / w).clamp(0.0, 1.0), ((f32::from(p.y) - y) / h).clamp(0.0, 1.0))
    }

    fn preview_down(&mut self, p: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        if self.media.is_none() { return }
        let n = self.norm(p);
        match self.tool {
            Tool::Crop => { self.pdrag = Some(PDrag::Crop(n)); self.edit.crop = None; self.crop_ratio = None }
            Tool::Delogo => { self.pdrag = Some(PDrag::Delogo(n)); self.drawing = Some(Rect { x: n.0, y: n.1, w: 0.0, h: 0.0 }) }
            Tool::Image | Tool::Text => { self.pdrag = Some(PDrag::Move); self.place(n, cx) }
            _ => {}
        }
        cx.notify();
    }

    fn place(&mut self, n: (f32, f32), cx: &mut Context<Self>) {
        if self.tool == Tool::Image { if let Some(i) = &mut self.edit.image { (i.cx, i.cy) = n } }
        if self.tool == Tool::Text { if let Some(t) = &mut self.edit.text { (t.cx, t.cy) = n } }
        self.request_frame(cx);
    }

    fn preview_move(&mut self, p: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let n = self.norm(p);
        match self.pdrag {
            Some(PDrag::Crop(a)) => {
                let mut r = Rect::from_points(a, n);
                if let Some(ratio) = self.crop_ratio.filter(|_| r.w > 0.0) {
                    let (fw, fh) = self.edit.frame_dims((self.media.as_ref().map_or(1, |m| m.src_w), self.media.as_ref().map_or(1, |m| m.src_h)), false);
                    r.h = (r.w * fw as f32 / (fh as f32 * ratio)).min(1.0 - r.y.min(a.1));
                    r.y = if n.1 < a.1 { a.1 - r.h } else { a.1 };
                }
                self.edit.crop = (r.w > 0.01 && r.h > 0.01).then_some(r);
            }
            Some(PDrag::Delogo(a)) => self.drawing = Some(Rect::from_points(a, n)),
            Some(PDrag::Move) => self.place(n, cx),
            None => return,
        }
        cx.notify();
    }

    fn preview_up(&mut self, cx: &mut Context<Self>) {
        match self.pdrag.take() {
            Some(PDrag::Delogo(_)) => {
                if let Some(r) = self.drawing.take().filter(|r| r.w > 0.01 && r.h > 0.01) { self.edit.delogo.push(r); self.edited(cx) }
            }
            Some(PDrag::Crop(_)) | Some(PDrag::Move) => cx.notify(),
            None => {}
        }
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.stop_play();
        self.edit = Edit::default();
        self.crop_ratio = None;
        self.muted = false;
        self.tool = Tool::Trim;
        self.mode = Mode::Keep;
        if let Some(m) = &self.media { self.start = 0.0; self.end = m.dur }
        self.edited(cx);
    }

    fn key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if let Some((_, buf)) = &mut self.field {
            match k.key.as_str() {
                "enter" => return self.commit_field(cx),
                "escape" => self.field = None,
                "backspace" => { buf.pop(); }
                _ => match &k.key_char { Some(c) if c.chars().all(|ch| ch.is_ascii_digit() || matches!(ch, ':' | '.' | ',')) => buf.push_str(c), _ => return },
            }
            cx.notify();
            return;
        }
        if self.settings && k.key == "escape" { self.settings = false; cx.notify(); return }
        if self.editing_text {
            let m = &k.modifiers;
            if let Some(t) = self.edit.text.as_mut() {
                match k.key.as_str() {
                    "backspace" => { t.text.pop(); }
                    "enter" | "escape" => self.editing_text = false,
                    _ => match &k.key_char { Some(c) if !m.control && !m.platform => t.text.push_str(c), _ => return },
                }
            }
            self.edited(cx);
        } else if self.media.is_some() && !self.settings && !k.modifiers.control && !k.modifiers.platform {
            let fr = 1.0 / self.media.as_ref().map_or(30.0, |m| m.fps);
            let big = if k.modifiers.shift { 1.0 } else { fr };
            match k.key.as_str() {
                "space" => self.toggle_play(cx),
                "left" => self.move_pos(-big, cx),
                "right" => self.move_pos(big, cx),
                "i" => self.mark(Drag::Start, cx),
                "o" => self.mark(Drag::End, cx),
                "home" => self.seek(self.start, cx),
                "end" => self.seek(self.end, cx),
                "=" | "+" => self.zoom_by(1.5, self.pos, cx),
                "-" => self.zoom_by(1.0 / 1.5, self.pos, cx),
                _ => {}
            }
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(m), Some(g)) = (self.media.clone(), self.gpus.clone()) else { return };
        if self.export.is_some() { return }
        self.stop_play();
        if self.audio_only && !m.has_audio {
            self.status = "Este vídeo não tem faixa de áudio.".into();
            cx.notify();
            return;
        }
        let stem = m.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let ext = if self.audio_only { self.afmt.ext() } else { self.fmt.ext() };
        let name = format!("{stem}_cortado.{ext}");
        let dir = m.path.parent().unwrap_or(Path::new("/")).to_path_buf();
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(out))) = rx.await else { return };
            this.update(cx, |this, cx| this.run_export(m, g, out, cx)).ok();
        }).detach();
    }

    fn run_export(&mut self, m: Arc<Media>, g: Arc<Gpus>, out: PathBuf, cx: &mut Context<Self>) {
        let (s, e) = (self.start, self.end);
        let segs: Vec<(f64, f64)> = match self.mode {
            Mode::Keep => vec![(s, e)],
            Mode::Remove => [(0.0, s), (e, m.dur)].into_iter().filter(|(a, b)| b - a > 0.05).collect(),
        };
        if segs.is_empty() || out == m.path {
            self.status = if out == m.path { "Escolha um arquivo de saída diferente do original.".into() } else { "Nada sobrou para exportar.".into() };
            cx.notify();
            return;
        }
        let audio = self.audio_only;
        let (enc, warn) = match g.resolve(self.cfg.enc, self.codec) {
            Ok(e) => (e, None),
            Err(_) if audio || self.copy && self.edit.is_default() => (gpu::Encoder { backend: Backend::Cpu, node: None }, None),
            Err(why) => {
                let name = self.cfg.enc.map_or("GPU", |b| b.name());
                if !self.cfg.fallback_cpu {
                    self.status = format!("{name} indisponível: {why}. Escolha outro codificador em Configurações (⚙).").into();
                    cx.notify();
                    return;
                }
                (gpu::Encoder { backend: Backend::Cpu, node: None }, Some(format!("⚠ {name} indisponível ({why}); exportando com a CPU.")))
            }
        };
        let job = export::Job {
            input: m.path.clone(), output: out.clone(), segs, codec: self.codec, enc, fallback_cpu: self.cfg.fallback_cpu,
            copy: self.copy && self.edit.is_default() && !self.audio_only, audio: self.audio_only.then_some(self.afmt),
            edit: self.edit.clone(), src: (m.src_w, m.src_h),
        };
        let prog = Arc::new(Mutex::new(export::Prog { info: warn.unwrap_or_default(), ..Default::default() }));
        self.export = Some(prog.clone());
        self.status = "Exportando…".into();
        let t0 = Instant::now();
        let p2 = prog.clone();
        std::thread::spawn(move || { let r = export::run(&job, &p2); p2.lock().unwrap().done = Some(r); });
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let fin = this.update(cx, |this, cx| {
                let done = prog.lock().unwrap().done.take();
                if let Some(r) = done {
                    this.export = None;
                    this.status = match r {
                        Ok(how) => format!("Salvo em {} — {how}, {:.1}s", out.display(), t0.elapsed().as_secs_f32()),
                        Err(e) => format!("Falha ao exportar: {e}"),
                    }.into();
                }
                cx.notify();
                this.export.is_none()
            }).unwrap_or(true);
            if fin { break }
        }).detach();
    }

    fn gpu_label(&self) -> String {
        let Some(g) = &self.gpus else { return "Detectando GPU…".into() };
        let names = if g.list.is_empty() { "nenhuma GPU encontrada".to_string() } else { g.list.iter().map(|x| x.name.clone()).collect::<Vec<_>>().join(" + ") };
        match g.resolve(self.cfg.enc, self.codec) {
            Ok(e) if e.backend == Backend::Cpu => format!("{names} → exportando com a CPU ({})", enc_name(Backend::Cpu, self.codec)),
            Ok(e) => format!("{names} → {} [GPU]", enc_name(e.backend, self.codec)),
            Err(_) => format!("{names} → ⚠ {} indisponível ({})", self.cfg.enc.map_or("GPU", |b| b.name()), if self.cfg.fallback_cpu { "usará CPU" } else { "escolha outro em ⚙" }),
        }
    }

    fn set_cfg(&mut self, f: impl FnOnce(&mut Settings), cx: &mut Context<Self>) { f(&mut self.cfg); settings::save(&self.cfg); cx.notify() }

    /// Campo de tempo: clique, digite (90, 1:30, 1:02:03.5) e Enter.
    fn time_field(&self, id: &'static str, f: Field, val: f64, cx: &mut Context<Self>) -> Stateful<Div> {
        let ed = self.field.as_ref().filter(|(g, _)| *g == f).map(|(_, b)| b.clone());
        div().id(id).w(px(104.0)).h(px(36.0)).flex().items_center().justify_center().rounded_md().cursor_text().text_sm().whitespace_nowrap()
            .bg(rgb(PANEL)).border_1().border_color(rgb(if ed.is_some() { ACCENT } else { PANEL2 }))
            .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| { t.field = Some((f, String::new())); cx.notify() }))
            .child(match ed {
                Some(b) if b.is_empty() => div().text_color(rgb(MUTED)).child(format!("{}▏", fmt_t(val))),
                Some(b) => div().child(format!("{b}▏")),
                None => div().child(fmt_t(val)),
            })
    }

    // ---------- painéis de cada ferramenta ----------

    fn panel(&mut self, m: &Media, cx: &mut Context<Self>) -> AnyElement {
        let row = || div().flex().flex_wrap().items_center().gap_3();
        let step = |id: &'static str, ic: &'static str| ibtn(id, ic, "", false);
        match self.tool {
            Tool::Trim => {
                let fps = m.fps;
                let fr = 1.0 / fps;
                let mv = |id: &'static str, ic: &'static str, d: f64, cx: &mut Context<Self>| ibtn(id, ic, "", false).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.move_pos(d, cx)));
                let cursor = div().flex().items_center().gap_1().child(label("Cursor"))
                    .child(mv("p-1s", "skip_b", -1.0, cx)).child(mv("p-1f", "prev", -fr, cx))
                    .child(self.time_field("f-pos", Field::Pos, self.pos, cx))
                    .child(mv("p+1f", "next", fr, cx)).child(mv("p+1s", "skip_f", 1.0, cx));
                let sel = div().flex().items_center().gap_1()
                    .child(label("Início")).child(self.time_field("f-start", Field::Start, self.start, cx))
                    .child(ibtn("mk-in", "mark_in", "", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.mark(Drag::Start, cx))))
                    .child(div().w(px(8.0)))
                    .child(label("Fim")).child(self.time_field("f-end", Field::End, self.end, cx))
                    .child(ibtn("mk-out", "mark_out", "", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.mark(Drag::End, cx))));
                let zoom = div().flex().items_center().gap_1().child(label("Zoom"))
                    .child(ibtn("z-", "zoom_out", "", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.zoom_by(1.0 / 1.6, t.pos, cx))))
                    .child(ibtn("z+", "zoom_in", "", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.zoom_by(1.6, t.pos, cx))))
                    .child(ibtn("z-fit", "fit", "", self.zoom == 1.0).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.fit(cx))))
                    .child(ibtn("z-sel", "zoom_sel", "", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.zoom_selection(cx))))
                    .child(label(format!("{:.1}x", self.zoom)));
                div().flex().flex_col().gap_2()
                    .child(row().child(cursor).child(zoom))
                    .child(row().child(sel)
                        .child(label(format!("Seleção {} · {} quadros", fmt_t(self.end - self.start), ((self.end - self.start) * fps).round() as u64)))
                        .child(div().flex().gap_1()
                            .child(chip("keep", "Manter seleção", self.mode == Mode::Keep).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.mode = Mode::Keep; cx.notify() })))
                            .child(chip("rem", "Remover seleção", self.mode == Mode::Remove).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.mode = Mode::Remove; cx.notify() })))))
                    .child(label("Teclas: ←/→ quadro · Shift+←/→ 1 s · I início · O fim · Home/End · +/− zoom · roda do mouse na linha do tempo = zoom (Shift = rolar)"))
                    .into_any_element()
            }
            Tool::Crop => {
                let (fw, fh) = self.edit.frame_dims((m.src_w, m.src_h), false);
                let presets: [(&str, Option<f32>); 6] = [("Livre", None), ("1:1", Some(1.0)), ("16:9", Some(16.0 / 9.0)), ("9:16", Some(9.0 / 16.0)), ("4:3", Some(4.0 / 3.0)), ("3:4", Some(0.75))];
                row().child(label("Proporção"))
                    .children(presets.into_iter().enumerate().map(|(i, (n, r))| {
                        chip(("crop", i), n, self.crop_ratio == r && (r.is_some() || self.edit.crop.is_some()))
                            .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                                t.crop_ratio = r;
                                t.edit.crop = r.map(|r| Rect::with_ratio(r, fw, fh));
                                cx.notify();
                            }))
                    }))
                    .child(chip("crop-clear", "Sem recorte", self.edit.crop.is_none()).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.edit.crop = None; t.crop_ratio = None; cx.notify() })))
                    .child(label(match self.edit.crop { Some(_) => { let (w, h) = self.edit.frame_dims((m.src_w, m.src_h), true); format!("{w}×{h} px") } None => "arraste no vídeo para marcar a área".into() }))
                    .into_any_element()
            }
            Tool::Rotate => row().child(ibtn("rl", "rot_l", "Esquerda", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.edit.rot = (t.edit.rot + 3) % 4; t.edited(cx) })))
                .child(ibtn("rr", "rot_r", "Direita", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.edit.rot = (t.edit.rot + 1) % 4; t.edited(cx) })))
                .child(label(format!("{}°", self.edit.rot as u32 * 90))).into_any_element(),
            Tool::Flip => row().child(ibtn("fv", "flip_v", "Inverter verticalmente", self.edit.flip_v).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.edit.flip_v = !t.edit.flip_v; t.edited(cx) })))
                .child(ibtn("fh", "flip_h", "Inverter horizontalmente", self.edit.flip_h).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.edit.flip_h = !t.edit.flip_h; t.edited(cx) })))
                .into_any_element(),
            Tool::Res => {
                let (ow, oh) = self.edit.out_dims((m.src_w, m.src_h));
                row().child(label("Resolução"))
                    .children([None, Some(480u32), Some(360), Some(240)].into_iter().enumerate().map(|(i, r)| {
                        chip(("res", i), r.map_or("Original".to_string(), |r| format!("{r}p")), self.edit.res == r)
                            .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| { t.edit.res = r; cx.notify() }))
                    }))
                    .child(label(format!("saída {ow}×{oh}"))).into_any_element()
            }
            Tool::Volume => {
                let (vol, muted) = (self.edit.volume, self.muted);
                row().child(ibtn("mute", if muted || vol == 0 { "vol_off" } else { "vol" }, "", muted || vol == 0).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.set_volume(t.edit.volume, !t.muted, cx))))
                    .child(step("vol-", "minus").on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.set_volume(t.edit.volume.saturating_sub(10), false, cx))))
                    .child(div().w(px(52.0)).flex().justify_center().text_sm().child(format!("{vol}%")))
                    .child(step("vol+", "plus").on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.set_volume(t.edit.volume + 10, false, cx))))
                    .child(chip("vol100", "100%", vol == 100).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.set_volume(100, false, cx))))
                    .child(label(if m.has_audio { "vale também na exportação" } else { "este vídeo não tem áudio" })).into_any_element()
            }
            Tool::Speed => row().child(label("Velocidade"))
                .children([0.25f32, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0].into_iter().enumerate().map(|(i, v)| {
                    chip(("spd", i), format!("{v}x"), self.edit.speed == v).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| { t.edit.speed = v; cx.notify() }))
                })).child(label("aplicada na exportação")).into_any_element(),
            Tool::Repeat => row().child(label("Repetir"))
                .children((1..=5u32).map(|n| chip(("rep", n as usize), format!("{n}x"), self.edit.repeat == n)
                    .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| { t.edit.repeat = n; cx.notify() }))))
                .child(label("aplicada na exportação")).into_any_element(),
            Tool::Stab => {
                let l = self.edit.stab;
                row().child(chip("stab-on", if l.is_some() { "Ligada" } else { "Desligada" }, l.is_some()).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.edit.stab = if t.edit.stab.is_some() { None } else { Some(5) }; cx.notify() })))
                    .child(step("st-", "minus").on_click(cx.listener(|t, _: &ClickEvent, _, cx| { if let Some(l) = &mut t.edit.stab { *l = l.saturating_sub(1).max(1) } cx.notify() })))
                    .child(div().w(px(80.0)).flex().justify_center().text_sm().child(l.map_or("—".into(), |l| format!("força {l}/10"))))
                    .child(step("st+", "plus").on_click(cx.listener(|t, _: &ClickEvent, _, cx| { if let Some(l) = &mut t.edit.stab { *l = (*l + 1).min(10) } cx.notify() })))
                    .child(label("aplicada na exportação")).into_any_element()
            }
            Tool::Image => {
                let sc = self.edit.image.as_ref().map(|i| i.scale);
                row().child(ibtn("img-pick", "image", if sc.is_some() { "Trocar imagem" } else { "Escolher imagem" }, false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.pick_image(cx))))
                    .when_some(sc, |d, s| d.child(step("im-", "minus").on_click(cx.listener(|t, _: &ClickEvent, _, cx| { if let Some(i) = &mut t.edit.image { i.scale = (i.scale - 0.05).max(0.05) } t.edited(cx) })))
                        .child(div().w(px(52.0)).flex().justify_center().text_sm().child(format!("{:.0}%", s * 100.0)))
                        .child(step("im+", "plus").on_click(cx.listener(|t, _: &ClickEvent, _, cx| { if let Some(i) = &mut t.edit.image { i.scale = (i.scale + 0.05).min(1.0) } t.edited(cx) })))
                        .child(ibtn("im-del", "trash", "Remover", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.edit.image = None; t.edited(cx) })))
                        .child(label("clique/arraste no vídeo para posicionar"))).into_any_element()
            }
            Tool::Text => {
                let tx = self.edit.text.clone().unwrap_or(TextOv { text: String::new(), cx: 0.5, cy: 0.85, size: 0.08, bold: false, italic: false, align: 1, color: 0xffffff });
                let ed = self.editing_text;
                let field = div().id("txt-field").w(px(220.0)).h(px(36.0)).px_3().flex().items_center().rounded_md().cursor_text().text_sm().overflow_hidden().whitespace_nowrap()
                    .bg(rgb(PANEL)).border_1().border_color(rgb(if ed { ACCENT } else { PANEL2 }))
                    .on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.editing_text = true; cx.notify() }))
                    .child(if tx.text.is_empty() && !ed { div().text_color(rgb(MUTED)).child("Clique e digite o texto") } else { div().child(format!("{}{}", tx.text, if ed { "▏" } else { "" })) });
                let upd = |f: fn(&mut TextOv)| move |t: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| { if let Some(x) = &mut t.edit.text { f(x) } t.edited(cx) };
                row().child(field)
                    .child(step("tx-", "minus").on_click(cx.listener(upd(|x| x.size = (x.size - 0.01).max(0.02)))))
                    .child(div().w(px(40.0)).flex().justify_center().text_sm().child(format!("{:.0}", tx.size * 100.0)))
                    .child(step("tx+", "plus").on_click(cx.listener(upd(|x| x.size = (x.size + 0.01).min(0.4)))))
                    .child(ibtn("tx-b", "bold", "", tx.bold).on_click(cx.listener(upd(|x| x.bold = !x.bold))))
                    .child(ibtn("tx-i", "italic", "", tx.italic).on_click(cx.listener(upd(|x| x.italic = !x.italic))))
                    .child(ibtn("al0", "al_l", "", tx.align == 0).on_click(cx.listener(upd(|x| x.align = 0))))
                    .child(ibtn("al1", "al_c", "", tx.align == 1).on_click(cx.listener(upd(|x| x.align = 1))))
                    .child(ibtn("al2", "al_r", "", tx.align == 2).on_click(cx.listener(upd(|x| x.align = 2))))
                    .child(div().flex().gap_1().children([0xffffffu32, 0x000000, 0xfacc15, 0xef4444, 0x22c55e, 0x3b82f6].into_iter().enumerate().map(|(i, c)| {
                        div().id(("col", i)).size(px(24.0)).rounded_full().cursor_pointer().bg(rgb(c)).border_2().border_color(rgb(if tx.color == c { ACCENT } else { PANEL2 }))
                            .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| { if let Some(x) = &mut t.edit.text { x.color = c } t.edited(cx) }))
                    })))
                    .child(label("clique/arraste no vídeo para posicionar")).into_any_element()
            }
            Tool::Delogo => {
                let n = self.edit.delogo.len();
                row().child(label(if n == 0 { "Arraste no vídeo para marcar as áreas a remover".to_string() } else { format!("{n} área(s) marcada(s)") }))
                    .when(n > 0, |d| d.child(ibtn("dl-undo", "reset", "Desfazer última", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.edit.delogo.pop(); t.edited(cx) })))
                        .child(ibtn("dl-clear", "trash", "Limpar", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.edit.delogo.clear(); t.edited(cx) })))).into_any_element()
            }
        }
    }

    fn run_scan(&mut self, cx: &mut Context<Self>) {
        let Some(g) = self.gpus.clone() else { return };
        self.scanning = true; cx.notify();
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { scan::run(&g) }).await;
            this.update(cx, |t, cx| { t.scan = Some(r); t.scanning = false; cx.notify() }).ok();
        }).detach();
    }

    fn settings_page(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        use export::AFmt;
        use scan::Level;
        let section = |t: &str| div().flex().flex_col().gap_2().p_3().rounded_md().bg(rgb(PANEL)).child(div().text_sm().child(t.to_string()));
        let has_audio = self.media.as_ref().is_none_or(|m| m.has_audio);
        let codec = self.codec;

        // ---- Saída
        let mut out = section("Saída").child(div().flex().flex_wrap().items_center().gap_3()
            .child(div().flex().items_center().gap_1().child(label("Tipo"))
                .child(ibtn("o-video", "film", "Vídeo", !self.audio_only).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.audio_only = false; cx.notify() })))
                .child(ibtn("o-audio", "music", "Só áudio", self.audio_only).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.audio_only = true; cx.notify() })))));
        out = if self.audio_only {
            out.child(div().flex().items_center().gap_1().child(label("Formato"))
                .child(chip("mp3", "MP3", self.afmt == AFmt::Mp3).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.afmt = AFmt::Mp3; cx.notify() })))
                .child(chip("m4a", "M4A", self.afmt == AFmt::M4a).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.afmt = AFmt::M4a; cx.notify() })))
                .child(chip("wav", "WAV", self.afmt == AFmt::Wav).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.afmt = AFmt::Wav; cx.notify() }))))
        } else {
            let can_copy = self.edit.is_default();
            out.child(div().flex().items_center().gap_1().child(label("Formato"))
                .child(chip("mp4", "MP4", self.fmt == Fmt::Mp4).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.fmt = Fmt::Mp4; cx.notify() })))
                .child(chip("mkv", "MKV", self.fmt == Fmt::Mkv).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.fmt = Fmt::Mkv; cx.notify() })))
                .child(chip("mov", "MOV", self.fmt == Fmt::Mov).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.fmt = Fmt::Mov; cx.notify() }))))
            .child(chip("copy", if can_copy { "Sem recodificação (instantâneo; corta nos quadros-chave)" } else { "Sem recodificação (indisponível com edições)" }, self.copy && can_copy)
                .opacity(if can_copy { 1.0 } else { 0.4 }).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.copy = !t.copy; cx.notify() })))
        };
        if !has_audio { out = out.child(div().text_xs().text_color(rgb(0xfbbf24)).child("O vídeo aberto não tem faixa de áudio.")) }

        // ---- Codificador
        let mut enc = section("Codificador de vídeo (exportação)").child(div().flex().flex_wrap().items_center().gap_3()
            .child(div().flex().items_center().gap_1().child(label("Codec"))
                .child(chip("h264", "H.264", codec == Codec::H264).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.codec = Codec::H264; cx.notify() })))
                .child(chip("h265", "H.265", codec == Codec::Hevc).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.codec = Codec::Hevc; cx.notify() }))))
            .child(chip("fb", "Se falhar, terminar na CPU", self.cfg.fallback_cpu).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.set_cfg(|c| c.fallback_cpu = !c.fallback_cpu, cx)))));
        match self.gpus.clone() {
            None => enc = enc.child(label("Detectando GPU…")),
            Some(g) => {
                let list = if g.list.is_empty() { "nenhuma GPU encontrada".to_string() } else { g.list.iter().map(|x| format!("{} ({})", x.name, if x.driver.is_empty() { "sem driver" } else { &x.driver })).collect::<Vec<_>>().join(" + ") };
                enc = enc.child(label(format!("GPU: {list}")));
                for (i, opt) in std::iter::once(None).chain(Backend::ALL.into_iter().map(Some)).enumerate() {
                    let sel = self.cfg.enc == opt;
                    let (title, sub, ok) = match opt {
                        None => ("Automático (recomendado)".to_string(), format!("Usa o melhor que funciona aqui: {}", enc_name(g.encoder(codec).backend, codec)), true),
                        Some(b) => match g.avail(b, codec) {
                            Ok(_) => (b.name().to_string(), format!("{} — {}", enc_name(b, codec), if b == Backend::Cpu { "processador".to_string() } else { g.gpu_of(b, codec).unwrap_or("GPU").to_string() }), true),
                            Err(m) => (b.name().to_string(), format!("indisponível: {}", m.chars().take(200).collect::<String>()), false),
                        },
                    };
                    enc = enc.child(div().id(("enc", i)).flex().items_start().gap_3().p_2().rounded_md().bg(rgb(if sel { PANEL2 } else { BG }))
                        .border_1().border_color(rgb(if sel { ACCENT } else { PANEL2 })).opacity(if ok { 1.0 } else { 0.6 })
                        .when(ok, |d| d.cursor_pointer().on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set_cfg(|c| c.enc = opt, cx))))
                        .child(div().mt_1().size(px(16.0)).flex_none().rounded_full().border_2().border_color(rgb(if sel { ACCENT } else { MUTED })).flex().items_center().justify_center()
                            .when(sel, |d| d.child(div().size(px(8.0)).rounded_full().bg(rgb(ACCENT)))))
                        .child(div().flex().flex_col().min_w_0().child(div().text_sm().child(title))
                            .child(div().text_xs().text_color(rgb(if ok { MUTED } else { 0xfbbf24 })).child(sub))));
                }
                if let Some(b) = self.cfg.enc.filter(|b| g.avail(*b, codec).is_err()) {
                    enc = enc.child(div().text_xs().text_color(rgb(0xfbbf24)).child(format!("{} não está disponível para {}: {}.", b.name(), if codec == Codec::H264 { "H.264" } else { "H.265" },
                        if self.cfg.fallback_cpu { "a exportação vai terminar na CPU (e avisar)" } else { "a exportação será bloqueada até você escolher outro" })));
                }
            }
        }
        enc = enc.child(div().text_xs().text_color(rgb(MUTED)).child("Durante a exportação o app mostra o uso real do motor de vídeo da GPU (codificação/decodificação). Monitores de sistema costumam mostrar só o motor gráfico, que quase não se mexe nesse trabalho."));

        // ---- Preview
        let pq = |id: &'static str, n: &'static str, v: PQ| chip(id, n, self.cfg.pq == v).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set_pq(v, cx)));
        let prev = section("Qualidade do preview").child(div().flex().items_center().gap_1()
            .child(pq("pq-hi", "Alta", PQ::High)).child(pq("pq-med", "Média", PQ::Med)).child(pq("pq-lo", "Baixa", PQ::Low)))
            .child(label("Alta = resolução original do arquivo (pesado em 4K) · Média = até 720p · Baixa = até 360p (leve)."));

        // ---- Sistema
        let mut sys = section("Sistema").child(div().flex().items_center().gap_1()
            .child(ibtn("scan-again", "scan", if self.scanning { "Verificando…" } else { "Verificar sistema" }, false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.run_scan(cx))))
            .child(ibtn("scan-copy-all", "copy", "Copiar relatório", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { if let Some(v) = &t.scan { cx.write_to_clipboard(ClipboardItem::new_string(scan::text(v))) } }))));
        for (i, c) in self.scan.clone().unwrap_or_default().into_iter().enumerate() {
            let color = match c.level { Level::Ok => 0x4ade80, Level::Warn => 0xfbbf24, Level::Bad => 0xf87171, Level::Info => 0x93c5fd };
            let mut row = div().flex().flex_col().gap_1().child(div().text_sm().text_color(rgb(color)).child(c.title.clone()));
            if !c.detail.is_empty() { row = row.child(div().text_xs().text_color(rgb(MUTED)).child(c.detail.clone())) }
            if let Some(f) = c.fix.clone() {
                let f2 = f.clone();
                row = row.child(div().flex().items_start().gap_2()
                    .child(div().flex_1().min_w_0().p_2().rounded_md().bg(rgb(0x0b1220)).text_xs().text_color(rgb(0xe6edf7)).child(f))
                    .child(ibtn(("fix-copy", i), "copy", "", false).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(f2.clone()))))));
            }
            sys = sys.child(row);
        }

        div().id("settings").flex_1().min_h_0().flex().flex_col().gap_3().overflow_y_scroll()
            .child(div().flex().items_center().gap_3()
                .child(ibtn("back", "prev", "Voltar", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.settings = false; cx.notify() })))
                .child(div().text_lg().child("Configurações")))
            .child(enc).child(prev).child(out).child(sys)
    }

    fn set_pq(&mut self, pq: PQ, cx: &mut Context<Self>) {
        if self.cfg.pq == pq { return }
        self.stop_play(); // o novo tamanho de quadro só vale depois do próximo quadro
        self.set_cfg(|c| c.pq = pq, cx);
        self.request_frame(cx);
    }

}

impl Focusable for Cutter {
    fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() }
}

impl Render for Cutter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vw = f32::from(window.viewport_size().width);
        let tl_w = (vw - 2.0 * PAD).max(100.0);
        let exporting = self.export.is_some();
        let root = div().id("root").track_focus(&self.focus).size_full().bg(rgb(BG)).text_color(rgb(0xe6edf7)).p(px(PAD)).gap_3()
            .flex().flex_col().overflow_hidden()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.key(ev, cx)))
            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| if let Some(f) = p.paths().first() { this.load(f.clone(), cx) }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if !ev.dragging() { return }
                if let Some(d) = this.drag {
                    let t = this.timeline_t(f32::from(ev.position.x), window);
                    this.apply_drag(d, t, cx);
                } else { this.preview_move(ev.position, cx) }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| { this.drag = None; this.preview_up(cx) }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| { this.drag = None; this.preview_up(cx) }));

        let header = div().flex().items_center().gap_3()
            .child(div().text_lg().whitespace_nowrap().child("Cortador de Vídeo"))
            .child(div().flex_1().min_w_0().text_xs().text_color(rgb(0x7dd3fc)).overflow_hidden().whitespace_nowrap().child(self.gpu_label()))
            .child(ibtn("gear", "gear", "", self.settings).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.settings = !this.settings;
                if this.settings && this.scan.is_none() { this.run_scan(cx) }
                cx.notify()
            })))
            .child(ibtn("open", "open", "Abrir", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_dialog(cx))));

        // Barra de status: durante a exportação mostra o encoder realmente usado e o uso de GPU/CPU
        let (frac, info) = match self.export.as_ref().map(|p| { let g = p.lock().unwrap(); (g.frac as f32, g.info.clone()) }) { Some((f, i)) => (Some(f), Some(i)), None => (None, None) };
        let status = div().min_h(px(20.0)).flex().items_center().gap_3().text_xs().text_color(rgb(MUTED))
            .when_some(frac, |d, f| d.child(div().w(px(160.0)).flex_none().h(px(8.0)).rounded_full().bg(rgb(PANEL)).child(div().h_full().w(px(160.0 * f.clamp(0.0, 1.0))).rounded_full().bg(rgb(ACCENT)))).child(format!("{:.0}%", f * 100.0)))
            .child(div().flex_1().min_w_0().overflow_hidden().child(info.filter(|i| !i.is_empty()).map(SharedString::from).unwrap_or_else(|| self.status.clone())));

        if self.settings { return root.child(header).child(self.settings_page(cx)).child(status) }
        let Some(m) = self.media.clone() else {
            return root.child(header).child(div().flex_1().flex().items_center().justify_center().text_color(rgb(MUTED)).child(self.status.clone())).child(status);
        };

        // Barra de ferramentas (só o ícone; a ativa mostra o nome)
        let toolbar = div().flex().flex_wrap().items_center().gap_2()
            .children(TOOLS.iter().enumerate().map(|(i, &(t, ic, name))| {
                ibtn(("tool", i), ic, if t == self.tool { name } else { "" }, t == self.tool).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_tool(t, cx)))
            }))
            .child(div().flex_1())
            .child(div().flex().items_center().gap_1().child(label("Preview"))
                .children([("pq-hi", "Alta", PQ::High), ("pq-med", "Média", PQ::Med), ("pq-lo", "Baixa", PQ::Low)].map(|(id, n, v)|
                    chip(id, n, self.cfg.pq == v).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set_pq(v, cx))))))
            .child(ibtn("reset", "reset", "Redefinir", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reset(cx))));

        // Preview + sobreposições
        let (cx0, cy0, cw, ch) = self.content_rect();
        let o = self.view.get().origin;
        let (ox, oy) = (cx0 - f32::from(o.x), cy0 - f32::from(o.y));
        let abs = |r: Rect| div().absolute().left(px(ox + r.x * cw)).top(px(oy + r.y * ch)).w(px(r.w * cw)).h(px(r.h * ch));
        let shade = |l: f32, t: f32, w: f32, h: f32| div().absolute().left(px(ox + l * cw)).top(px(oy + t * ch)).w(px(w * cw)).h(px(h * ch)).bg(rgb(0x000000)).opacity(0.55);
        let marker = |x: f32, y: f32| div().absolute().left(px(ox + x * cw - 9.0)).top(px(oy + y * ch - 9.0)).size(px(18.0)).rounded_full().border_2().border_color(rgb(ACCENT));
        let view = self.view.clone();
        let mut pv = div().id("preview").relative().flex_1().min_h(px(120.0)).w_full().overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _, cx| this.preview_down(ev.position, cx)))
            .child(canvas(move |b, _, _| view.set(b), |_, _, _, _| {}).absolute().size_full())
            .child(match &self.frame {
                Some(f) => img(ImageSource::Render(f.clone())).size_full().object_fit(ObjectFit::Contain).into_any_element(),
                None => div().size_full().bg(rgb(PANEL)).into_any_element(),
            });
        if self.tool == Tool::Crop {
            if let Some(c) = self.edit.crop {
                pv = pv.child(shade(0.0, 0.0, 1.0, c.y)).child(shade(0.0, c.y + c.h, 1.0, 1.0 - c.y - c.h))
                    .child(shade(0.0, c.y, c.x, c.h)).child(shade(c.x + c.w, c.y, 1.0 - c.x - c.w, c.h))
                    .child(abs(c).border_2().border_color(rgb(ACCENT)));
            }
        }
        if self.tool == Tool::Delogo {
            for r in self.edit.delogo.iter().chain(self.drawing.iter()) { pv = pv.child(abs(*r).border_2().border_color(rgb(0xfbbf24)).bg(rgb(0xfbbf24)).opacity(0.35)) }
        }
        if self.tool == Tool::Image { if let Some(i) = &self.edit.image { pv = pv.child(marker(i.cx, i.cy)) } }
        if self.tool == Tool::Text { if let Some(t) = &self.edit.text { pv = pv.child(marker(t.cx, t.cy)) } }

        // Linha do tempo (com zoom: mostra só a janela [off, off+span])
        let span = m.dur / self.zoom;
        let x = |t: f64| ((t - self.off) / span) as f32 * tl_w;
        let (xs, xe, xp) = (x(self.start), x(self.end), x(self.pos));
        let vis = |v: f32| v.clamp(0.0, tl_w);
        let strip = div().absolute().top_0().left_0().w(px(tl_w)).h(px(54.0)).flex().overflow_hidden().rounded_md().children(
            self.thumbs.iter().map(|t| match t {
                Some(i) => img(ImageSource::Render(i.clone())).w(px(tl_w / THUMBS as f32)).h(px(54.0)).into_any_element(),
                None => div().w(px(tl_w / THUMBS as f32)).h(px(54.0)).bg(rgb(PANEL)).into_any_element(),
            }),
        );
        let keep = self.mode == Mode::Keep;
        let dim = |l: f32, w: f32, on: bool| div().absolute().top_0().left(px(l)).w(px(w.max(0.0))).h(px(54.0)).bg(rgb(0x000000)).opacity(if on { 0.65 } else { 0.0 });
        let handle = |l: f32| div().absolute().top(px(-4.0)).left(px(l - 7.0)).w(px(14.0)).h(px(62.0)).rounded_md().bg(rgb(ACCENT)).flex().items_center().justify_center()
            .child(div().w(px(2.0)).h(px(24.0)).rounded_full().bg(rgb(0x04222a)));
        let timeline = div().relative().w(px(tl_w)).h(px(60.0)).mt_6().flex_none()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                let px_ = f32::from(ev.position.x) - PAD;
                let w = f32::from(window.viewport_size().width) - 2.0 * PAD;
                let sp = this.span();
                let (a, b) = (((this.start - this.off) / sp) as f32 * w, ((this.end - this.off) / sp) as f32 * w);
                let (da, db) = ((px_ - a).abs(), (px_ - b).abs());
                let d = if da.min(db) < 14.0 { if da <= db { Drag::Start } else { Drag::End } } else { Drag::Seek };
                this.drag = Some(d);
                let t = this.timeline_t(f32::from(ev.position.x), window);
                this.apply_drag(d, t, cx);
            }))
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                let d = ev.delta.pixel_delta(px(16.0));
                let (dx, dy) = (f32::from(d.x), f32::from(d.y));
                if ev.modifiers.shift || dx.abs() > dy.abs() {
                    let w = f32::from(window.viewport_size().width) - 2.0 * PAD;
                    this.off -= f64::from(if dx.abs() > dy.abs() { dx } else { dy }) / f64::from(w) * this.span();
                    this.clamp_view();
                    this.reload_thumbs(200, cx);
                    cx.notify();
                } else if dy != 0.0 {
                    let anchor = this.timeline_t(f32::from(ev.position.x), window);
                    this.zoom_by(if dy > 0.0 { 1.25 } else { 0.8 }, anchor, cx);
                }
            }))
            .child(strip)
            .child(dim(0.0, vis(xs), keep)).child(dim(vis(xe), tl_w - vis(xe), keep)).child(dim(vis(xs), vis(xe) - vis(xs), !keep))
            .when((-7.0..=tl_w + 7.0).contains(&xs), |d| d.child(handle(xs)))
            .when((-7.0..=tl_w + 7.0).contains(&xe), |d| d.child(handle(xe)))
            .when((0.0..=tl_w).contains(&xp), |d| d
                .child(div().absolute().top(px(-4.0)).left(px(xp - 1.0)).w(px(2.0)).h(px(62.0)).bg(rgb(0xffffff)))
                .child(div().absolute().top(px(-24.0)).left(px((xp - 40.0).clamp(0.0, tl_w - 80.0))).w(px(80.0)).py_0p5().rounded_md().bg(rgb(0xffffff)).text_color(rgb(0x000000)).text_xs().flex().justify_center().child(fmt_t(self.pos))));

        // Régua de tempo + mapa da janela visível
        let steps = [0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0];
        let step = steps.into_iter().find(|s| (*s / span) as f32 * tl_w >= 90.0).unwrap_or(3600.0);
        let (k0, k1) = ((self.off / step).ceil() as i64, ((self.off + span) / step).floor() as i64);
        let ruler = div().relative().w(px(tl_w)).h(px(30.0)).flex_none()
            .children((k0..=k1).take(80).map(|k| {
                let t = k as f64 * step;
                div().absolute().top_0().left(px(x(t))).child(div().w(px(1.0)).h(px(6.0)).bg(rgb(MUTED)))
                    .child(div().absolute().top(px(7.0)).left(px(3.0)).text_xs().text_color(rgb(MUTED)).whitespace_nowrap().child(fmt_tick(t, step)))
            }))
            .when(self.zoom > 1.0, |d| d.child(div().absolute().top(px(24.0)).left_0().w(px(tl_w)).h(px(4.0)).rounded_full().bg(rgb(PANEL))
                .child(div().absolute().top_0().left(px((self.off / m.dur) as f32 * tl_w)).w(px((tl_w / self.zoom as f32).max(6.0))).h(px(4.0)).rounded_full().bg(rgb(MUTED)))));

        // Barra de controle: reproduzir | painel da ferramenta | salvar
        let panel = self.panel(&m, cx);
        let controls = div().flex().flex_wrap().items_center().gap_3()
            .child(ibtn("play", if self.playing.is_some() { "pause" } else { "play" }, "", true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_play(cx))))
            .child(div().flex_1().min_w(px(200.0)).child(panel))
            .child(ibtn("save", "save", if exporting { "Exportando…" } else { "Salvar" }, !exporting).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.save(cx))));

        root.child(header).child(toolbar).child(pv).child(timeline).child(ruler).child(controls).child(status)
    }
}

fn main() {
    let arg = std::env::args().nth(1).map(PathBuf::from);
    gpui_platform::application().with_assets(icons::Assets).run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1100.0), px(800.0)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), window_min_size: Some(size(px(560.0), px(520.0))), ..Default::default() },
            |window, cx| {
                let v = cx.new(|cx| Cutter::new(cx, arg));
                let focus = v.read(cx).focus.clone();
                focus.focus(window, cx);
                v
            },
        ).detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempo_ida_e_volta() {
        assert_eq!(fmt_t(83.456), "01:23.456");
        assert_eq!(fmt_t(3723.5), "1:02:03.500");
        for (s, want) in [("90", 90.0), ("1:30", 90.0), ("1:02:03.5", 3723.5), ("1,5", 1.5), (" 0:00.040 ", 0.04)] { assert_eq!(parse_t(s), Some(want), "{s}") }
        for s in ["", "abc", "1:2:3:4", "-5", "1::2"] { assert_eq!(parse_t(s), None, "{s}") }
        assert_eq!(fmt_tick(75.0, 5.0), "01:15");
        assert_eq!(fmt_tick(75.5, 0.5), "01:15.5");
    }
}
