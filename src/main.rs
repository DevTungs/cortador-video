mod export;
mod gpu;
mod media;

use gpui::{
    App, Bounds, ClickEvent, Context, ExternalPaths, FocusHandle, Focusable, ImageSource, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Render, RenderImage, SharedString, Stateful, Window,
    WindowBounds, WindowOptions, div, img, prelude::*, px, rgb, size,
};
use gpu::{Backend, Codec, Gpus, enc_name};
use media::{Media, Player};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const PAD: f32 = 24.0;
const THUMBS: usize = 14;
const BG: u32 = 0x0e1726;
const PANEL: u32 = 0x1a2740;
const ACCENT: u32 = 0x22d3ee;

#[derive(Clone, Copy, PartialEq)]
enum Drag { Start, End, Seek }
#[derive(Clone, Copy, PartialEq)]
enum Mode { Keep, Remove }
#[derive(Clone, Copy, PartialEq)]
enum Fmt { Mp4, Mkv, Mov }
impl Fmt {
    fn ext(self) -> &'static str { match self { Fmt::Mp4 => "mp4", Fmt::Mkv => "mkv", Fmt::Mov => "mov" } }
}

struct Playing { player: Player, t0: f64, limit: f64, fps: f64, rev: u64 }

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
    volume: u32, // %
    muted: bool,
    audio_only: bool,
    afmt: export::AFmt,
    frame: Option<Arc<RenderImage>>,
    thumbs: Vec<Option<Arc<RenderImage>>>,
    drag: Option<Drag>,
    playing: Option<Playing>,
    play_gen: u64,
    load_gen: u64,
    inflight: bool,
    pending: bool,
    export: Option<Arc<Mutex<export::Prog>>>,
    status: SharedString,
    focus: FocusHandle,
}

fn fmt_t(t: f64) -> String {
    let t = t.max(0.0);
    let m = (t / 60.0) as u32;
    format!("{:02}:{:04.1}", m, t - m as f64 * 60.0)
}

fn button(id: &'static str, label: impl Into<SharedString>, on: bool) -> Stateful<gpui::Div> {
    div().id(id).px_3().py_1().rounded_md().cursor_pointer().text_sm()
        .bg(rgb(if on { ACCENT } else { PANEL })).text_color(rgb(if on { 0x04222a } else { 0xe6edf7 }))
        .hover(|s| s.opacity(0.85)).child(label.into())
}

impl Cutter {
    fn new(cx: &mut Context<Self>, arg: Option<PathBuf>) -> Self {
        let this = Self {
            gpus: None, media: None, start: 0.0, end: 0.0, pos: 0.0, mode: Mode::Keep, fmt: Fmt::Mp4, codec: Codec::H264,
            copy: false, volume: 100, muted: false, audio_only: false, afmt: export::AFmt::Mp3, frame: None, thumbs: vec![], drag: None, playing: None, play_gen: 0, load_gen: 0,
            inflight: false, pending: false, export: None, status: "Detectando GPU…".into(), focus: cx.focus_handle(),
        };
        cx.spawn(async move |this, cx| {
            let g = cx.background_executor().spawn(async { gpu::detect() }).await;
            this.update(cx, |this, cx| {
                if this.media.is_none() { this.status = "Abra um vídeo (botão, ou arraste o arquivo para cá).".into(); }
                this.gpus = Some(Arc::new(g));
                cx.notify();
            }).ok();
        }).detach();
        if let Some(p) = arg { this.load_later(p, cx) }
        this
    }

    fn load_later(&self, p: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| { this.update(cx, |this, cx| this.load(p, cx)).ok(); }).detach();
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

    fn load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.stop_play();
        self.load_gen += 1;
        let rev = self.load_gen;
        self.media = None;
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
                if this.load_gen != rev { return false }
                this.start = 0.0; this.end = m.dur; this.pos = 0.0;
                this.media = Some(m.clone());
                this.status = path.file_name().unwrap_or_default().to_string_lossy().into_owned().into();
                this.request_frame(cx);
                cx.notify();
                true
            }).unwrap_or(false);
            if !ok { return }
            for i in 0..THUMBS {
                let (m2, t) = (m.clone(), m.dur * (i as f64 + 0.5) / THUMBS as f64);
                let bytes = cx.background_executor().spawn(async move { media::grab(&m2.path, t, 96, 54) }).await;
                let alive = this.update(cx, |this, cx| {
                    if this.load_gen != rev { return false }
                    this.thumbs[i] = bytes.and_then(|b| media::to_image(96, 54, b));
                    cx.notify();
                    true
                }).unwrap_or(false);
                if !alive { return }
            }
        }).detach();
    }

    fn set_frame(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let Some(m) = self.media.clone() else { return };
        if let Some(new) = media::to_image(m.w, m.h, bytes) {
            if let Some(old) = self.frame.replace(new) { cx.drop_image(old, None) }
        }
    }

    /// Mostra o frame de `self.pos` (uma extração por vez; a mais recente vence).
    fn request_frame(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.media.clone() else { return };
        if self.inflight { self.pending = true; return }
        self.inflight = true;
        let (t, rev) = (self.pos, self.load_gen);
        cx.spawn(async move |this, cx| {
            let bytes = cx.background_executor().spawn(async move { media::grab(&m.path, t, m.w, m.h) }).await;
            this.update(cx, |this, cx| {
                this.inflight = false;
                if this.load_gen != rev { return }
                if let (Some(b), None) = (bytes, &this.playing) { this.set_frame(b, cx) }
                if std::mem::take(&mut this.pending) { this.request_frame(cx) }
                cx.notify();
            }).ok();
        }).detach();
    }

    fn seek(&mut self, t: f64, cx: &mut Context<Self>) {
        let Some(dur) = self.media.as_ref().map(|m| m.dur) else { return };
        self.stop_play();
        self.pos = t.clamp(0.0, dur);
        self.request_frame(cx);
        cx.notify();
    }

    /// Muda volume/mudo; se estiver tocando, recomeça do ponto atual com o novo volume.
    fn set_audio(&mut self, volume: u32, muted: bool, cx: &mut Context<Self>) {
        self.volume = volume.min(150);
        self.muted = muted;
        if self.playing.is_some() { self.stop_play(); self.toggle_play(cx) }
        cx.notify();
    }

    fn stop_play(&mut self) {
        self.play_gen += 1;
        if let Some(p) = self.playing.take() { p.player.kill() }
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.playing.is_some() { self.stop_play(); cx.notify(); return }
        let Some(m) = self.media.clone() else { return };
        let keep = self.mode == Mode::Keep;
        let limit = if keep { self.end } else { m.dur };
        let mut t0 = self.pos;
        if (keep && (t0 < self.start || t0 >= self.end - 0.05)) || t0 >= m.dur - 0.05 { t0 = if keep { self.start } else { 0.0 } }
        match media::play(&m.path, t0, m.w, m.h, (m.has_audio && !self.muted && self.volume > 0).then_some((limit - t0, self.volume as f64 / 100.0))) {
            Err(e) => self.status = e.into(),
            Ok(player) => {
                self.play_gen += 1;
                let rev = self.play_gen;
                self.pos = t0;
                self.playing = Some(Playing { player, t0, limit, fps: m.fps, rev });
                cx.spawn(async move |this, cx| loop {
                    cx.background_executor().timer(Duration::from_millis(33)).await;
                    if !this.update(cx, |this, cx| this.tick(rev, cx)).unwrap_or(false) { break }
                }).detach();
            }
        }
        cx.notify();
    }

    fn tick(&mut self, rev: u64, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.playing.as_ref().filter(|p| p.rev == rev) else { return false };
        let (frame, t, limit, done) = (p.player.take_frame(), p.t0 + p.player.count() as f64 / p.fps, p.limit, p.player.done());
        if let Some(b) = frame { self.set_frame(b, cx) }
        self.pos = t.min(limit);
        if t >= limit || done { self.stop_play() }
        cx.notify();
        self.playing.is_some()
    }

    fn timeline_t(&self, x: f32, window: &Window) -> f64 {
        let w = f32::from(window.viewport_size().width) - 2.0 * PAD;
        self.media.as_ref().map_or(0.0, |m| ((x - PAD) / w).clamp(0.0, 1.0) as f64 * m.dur)
    }

    fn apply_drag(&mut self, d: Drag, t: f64, cx: &mut Context<Self>) {
        match d {
            Drag::Start => { self.start = t.min(self.end - 0.1).max(0.0); self.seek(self.start, cx) }
            Drag::End => { self.end = t.max(self.start + 0.1); self.seek(self.end, cx) }
            Drag::Seek => self.seek(t, cx),
        }
    }

    fn nudge(&mut self, d: Drag, delta: f64, cx: &mut Context<Self>) {
        let Some(m) = &self.media else { return };
        let t = if d == Drag::Start { self.start + delta } else { self.end + delta };
        let t = t.clamp(0.0, m.dur);
        self.apply_drag(d, t, cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(m), Some(g)) = (self.media.clone(), self.gpus.clone()) else { return };
        if self.export.is_some() { return }
        self.stop_play();
        let stem = m.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if self.audio_only && !m.has_audio {
            self.status = "Este vídeo não tem faixa de áudio.".into();
            cx.notify();
            return;
        }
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
        let job = export::Job { input: m.path.clone(), output: out.clone(), segs, codec: self.codec, enc: g.encoder(self.codec).clone(), copy: self.copy && !self.audio_only, audio: self.audio_only.then_some(self.afmt) };
        let prog = Arc::new(Mutex::new(export::Prog::default()));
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
        let e = g.encoder(self.codec);
        let how = if e.backend == Backend::Cpu { "CPU (sem encoder de GPU funcional)" } else { "GPU" };
        format!("{names} → {} [{how}]", enc_name(e.backend, self.codec))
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
        let root = div().id("root").track_focus(&self.focus).size_full().bg(rgb(BG)).text_color(rgb(0xe6edf7)).p(px(PAD)).gap_4()
            .flex().flex_col()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| if ev.keystroke.key == "space" { this.toggle_play(cx) }))
            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| if let Some(f) = p.paths().first() { this.load(f.clone(), cx) }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if let (Some(d), true) = (this.drag, ev.dragging()) {
                    let t = this.timeline_t(f32::from(ev.position.x), window);
                    this.apply_drag(d, t, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| this.drag = None))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| this.drag = None));

        // Cabeçalho
        let header = div().flex().items_center().gap_3()
            .child(div().text_xl().child("Cortador de Vídeo"))
            .child(div().flex_1().text_xs().text_color(rgb(0x7dd3fc)).child(self.gpu_label()))
            .child(button("open", "Abrir arquivo", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_dialog(cx))));

        let Some(m) = self.media.clone() else {
            return root.child(header).child(div().flex_1().flex().items_center().justify_center().text_color(rgb(0x94a3b8)).child(self.status.clone()));
        };

        // Preview
        let preview = div().flex_1().flex().items_center().justify_center().child(match &self.frame {
            Some(f) => img(ImageSource::Render(f.clone())).w(px(m.w as f32)).h(px(m.h as f32)).into_any_element(),
            None => div().w(px(m.w as f32)).h(px(m.h as f32)).bg(rgb(PANEL)).into_any_element(),
        });

        // Timeline
        let x = |t: f64| (t / m.dur) as f32 * tl_w;
        let (xs, xe, xp) = (x(self.start), x(self.end), x(self.pos));
        let strip = div().absolute().top_0().left_0().w(px(tl_w)).h(px(54.0)).flex().overflow_hidden().rounded_md().children(
            self.thumbs.iter().map(|t| match t {
                Some(i) => img(ImageSource::Render(i.clone())).w(px(tl_w / THUMBS as f32)).h(px(54.0)).into_any_element(),
                None => div().w(px(tl_w / THUMBS as f32)).h(px(54.0)).bg(rgb(PANEL)).into_any_element(),
            }),
        );
        let dim = |l: f32, w: f32| div().absolute().top_0().left(px(l)).w(px(w.max(0.0))).h(px(54.0)).bg(rgb(0x000000)).opacity(if self.mode == Mode::Keep { 0.65 } else { 0.0 });
        let removed = div().absolute().top_0().left(px(xs)).w(px((xe - xs).max(0.0))).h(px(54.0)).bg(rgb(0x000000)).opacity(if self.mode == Mode::Remove { 0.65 } else { 0.0 });
        let handle = |l: f32| div().absolute().top(px(-3.0)).left(px(l - 5.0)).w(px(10.0)).h(px(60.0)).rounded_sm().bg(rgb(ACCENT));
        let timeline = div().relative().w(px(tl_w)).h(px(60.0)).mt_6()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                let px_ = f32::from(ev.position.x) - PAD;
                let w = f32::from(window.viewport_size().width) - 2.0 * PAD;
                let m_dur = this.media.as_ref().map_or(1.0, |m| m.dur);
                let (a, b) = ((this.start / m_dur) as f32 * w, (this.end / m_dur) as f32 * w);
                let d = if (px_ - a).abs() < 12.0 { Drag::Start } else if (px_ - b).abs() < 12.0 { Drag::End } else { Drag::Seek };
                this.drag = Some(d);
                let t = this.timeline_t(f32::from(ev.position.x), window);
                this.apply_drag(d, t, cx);
            }))
            .child(strip)
            .child(dim(0.0, xs)).child(dim(xe, tl_w - xe)).child(removed)
            .child(handle(xs)).child(handle(xe))
            .child(div().absolute().top(px(-4.0)).left(px(xp - 1.0)).w(px(2.0)).h(px(62.0)).bg(rgb(0xffffff)))
            .child(div().absolute().top(px(-24.0)).left(px((xp - 28.0).clamp(0.0, tl_w - 56.0))).w(px(56.0)).py_0p5().rounded_md().bg(rgb(0xffffff)).text_color(rgb(0x000000)).text_xs().flex().justify_center().child(fmt_t(self.pos)));

        // Controles
        let stepper = |id: &'static str, label: &'static str, d: Drag, val: f64, cx: &mut Context<Self>| {
            let (idm, idp): (&'static str, &'static str) = if d == Drag::Start { ("s-", "s+") } else { ("e-", "e+") };
            div().flex().items_center().gap_2()
                .child(div().text_xs().text_color(rgb(0x94a3b8)).child(label))
                .child(button(idm, "-", false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.nudge(d, -0.1, cx))))
                .child(div().id(id).w(px(64.0)).flex().justify_center().child(fmt_t(val)))
                .child(button(idp, "+", false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.nudge(d, 0.1, cx))))
        };
        let play_label = if self.playing.is_some() { "Pausar" } else { "Reproduzir" };
        let row1 = div().flex().items_center().gap_5()
            .child(button("play", play_label, true).w(px(100.0)).flex().justify_center().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_play(cx))))
            .child(stepper("sv", "Início", Drag::Start, self.start, cx))
            .child(stepper("ev", "Fim", Drag::End, self.end, cx))
            .child(div().text_xs().text_color(rgb(0x94a3b8)).child(format!("Seleção: {}", fmt_t(self.end - self.start))))
            .child(div().flex().gap_1()
                .child(button("keep", "Manter seleção", self.mode == Mode::Keep).on_click(cx.listener(|this, _: &ClickEvent, _, cx| { this.mode = Mode::Keep; cx.notify() })))
                .child(button("rem", "Remover seleção", self.mode == Mode::Remove).on_click(cx.listener(|this, _: &ClickEvent, _, cx| { this.mode = Mode::Remove; cx.notify() }))));

        let seg = |id: &'static str, l: &'static str, on: bool| button(id, l, on);
        let label = |t: &'static str| div().text_xs().text_color(rgb(0x94a3b8)).mr_1().child(t);
        let mut row2 = div().flex().items_center().gap_5()
            .child(div().flex().items_center().gap_1().child(label("Saída"))
                .child(seg("o-video", "Vídeo", !self.audio_only).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.audio_only = false; cx.notify() })))
                .child(seg("o-audio", "Só áudio", self.audio_only).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.audio_only = true; cx.notify() }))));
        row2 = if self.audio_only {
            use export::AFmt;
            row2.child(div().flex().items_center().gap_1().child(label("Formato"))
                .child(seg("mp3", "MP3", self.afmt == AFmt::Mp3).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.afmt = AFmt::Mp3; cx.notify() })))
                .child(seg("m4a", "M4A", self.afmt == AFmt::M4a).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.afmt = AFmt::M4a; cx.notify() })))
                .child(seg("wav", "WAV", self.afmt == AFmt::Wav).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.afmt = AFmt::Wav; cx.notify() }))))
        } else {
            row2.child(div().flex().items_center().gap_1().child(label("Formato"))
                .child(seg("mp4", "MP4", self.fmt == Fmt::Mp4).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.fmt = Fmt::Mp4; cx.notify() })))
                .child(seg("mkv", "MKV", self.fmt == Fmt::Mkv).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.fmt = Fmt::Mkv; cx.notify() })))
                .child(seg("mov", "MOV", self.fmt == Fmt::Mov).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.fmt = Fmt::Mov; cx.notify() }))))
            .child(div().flex().items_center().gap_1().opacity(if self.copy { 0.4 } else { 1.0 }).child(label("Codec"))
                .child(seg("h264", "H.264", self.codec == Codec::H264).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.codec = Codec::H264; cx.notify() })))
                .child(seg("h265", "H.265", self.codec == Codec::Hevc).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.codec = Codec::Hevc; cx.notify() }))))
            .child(seg("copy", "Sem recodificação (instantâneo, corta no keyframe)", self.copy).on_click(cx.listener(|t, _: &ClickEvent, _, cx| { t.copy = !t.copy; cx.notify() })))
        };
        let row2 = row2.child(div().flex_1())
            .when(!m.has_audio, |d| d.child(div().text_xs().text_color(rgb(0xfbbf24)).child("sem faixa de áudio")))
            .child(button("save", if exporting { "Exportando…" } else { "Salvar" }, !exporting).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.save(cx))));

        let frac = self.export.as_ref().map(|p| p.lock().unwrap().frac as f32);
        let (vol, muted) = (self.volume, self.muted);
        let volume = div().flex().items_center().gap_2().opacity(if m.has_audio { 1.0 } else { 0.4 })
            .child(button("mute", if muted || vol == 0 { "Mudo" } else { "Som" }, muted || vol == 0).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set_audio(t.volume, !t.muted, cx))))
            .child(button("vol-", "-", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.set_audio(t.volume.saturating_sub(10), false, cx))))
            .child(div().w(px(44.0)).flex().justify_center().child(format!("{}%", if muted { 0 } else { vol })))
            .child(button("vol+", "+", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.set_audio(t.volume + 10, false, cx))));
        let status = div().h(px(32.0)).flex().items_center().gap_4().text_xs().text_color(rgb(0x94a3b8)).child(volume)
            .when_some(frac, |d, f| d.child(div().w(px(240.0)).h(px(8.0)).rounded_full().bg(rgb(PANEL)).child(div().h_full().w(px(240.0 * f.clamp(0.0, 1.0))).rounded_full().bg(rgb(ACCENT)))).child(format!("{:.0}%", f * 100.0)))
            .child(self.status.clone());

        root.child(header).child(preview).child(timeline).child(row1).child(row2).child(status)
    }
}

fn main() {
    let arg = std::env::args().nth(1).map(PathBuf::from);
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1100.0), px(780.0)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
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
