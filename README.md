# Cortador de Vídeo

Editor de vídeo simples para Linux, só para **cortar e exportar** — inspirado no online-video-cutter.com.
Feito em Rust com [GPUI](https://gpui.rs); a exportação usa a GPU.

- Linha do tempo com miniaturas, marcadores de início/fim, reprodução com áudio, volume e mudo e ajuste fino de ±0,1 s
- Ferramentas: aparar, recortar, girar, espelhar, resolução, volume, velocidade, repetir, estabilizar, adicionar imagem, adicionar texto e remover logo — todas no PC, sem upload
- **Manter seleção** ou **Remover seleção** (corta o miolo e junta as pontas)
- **Exportar só o áudio** (MP3, M4A ou WAV), também com "Remover seleção"
- Saída MP4, MKV ou MOV, H.264 ou H.265, ou **sem recodificação** (instantâneo, corta no keyframe)
- Ao abrir, detecta a GPU e testa de verdade cada encoder: NVIDIA → NVENC; AMD/Intel → VAAPI, depois AMF, depois Vulkan; senão CPU (x264/x265)
- Se o caminho 100% GPU falhar para um arquivo, tenta decodificar na CPU e codificar na GPU, e só então cai para CPU

## Requisitos
`ffmpeg` e `ffprobe` no PATH (com os encoders de hardware), drivers da sua GPU (Mesa/VAAPI ou NVIDIA) e, para o seletor de arquivos, `xdg-desktop-portal`.

## Rodar
```bash
cargo run --release -- video.mp4
```
Sem argumento: botão "Abrir arquivo" ou arraste o vídeo para a janela. Espaço = reproduzir/pausar.

## Pacotes
```bash
packaging/build.sh arch   # .pkg.tar.zst (Arch/CachyOS/Manjaro)
packaging/build.sh rpm    # .rpm (Fedora/openSUSE)
```
Saída em `dist/`. Os pacotes também ficam nos [Releases](../../releases).
O RPM foi gerado em Arch e não foi testado em Fedora.

## Testes
`cargo test --release` corta um vídeo gerado nos três modos (manter, remover, cópia) e confere as durações.
