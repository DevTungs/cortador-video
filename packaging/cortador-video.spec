%global debug_package %{nil}

Name:           cortador-video
Version:        0.4.2
Release:        1%{?dist}
Summary:        Cortador de vídeo simples com exportação por GPU
License:        LicenseRef-unspecified
URL:            https://online-video-cutter.com/pt/
Source0:        %{name}-%{version}.tar.gz

BuildRequires:  cargo
BuildRequires:  clang
BuildRequires:  cmake
BuildRequires:  pkgconfig(wayland-client)
BuildRequires:  pkgconfig(xkbcommon)
BuildRequires:  pkgconfig(xkbcommon-x11)
BuildRequires:  pkgconfig(fontconfig)
BuildRequires:  pkgconfig(xcb)

# ffmpeg com os encoders de hardware (no Fedora: ffmpeg do RPM Fusion)
Requires:       /usr/bin/ffmpeg
Requires:       /usr/bin/ffprobe
Requires:       libva
Requires:       vulkan-loader
Requires:       libxkbcommon
Requires:       fontconfig
Recommends:     pciutils
Recommends:     xdg-desktop-portal
Recommends:     mesa-va-drivers

%description
Editor de vídeo simples, só para cortar e exportar (Rust + GPUI). Detecta a GPU
ao abrir e exporta com o encoder de hardware que funcionar: VAAPI (AMD/Intel),
NVENC (NVIDIA), AMF ou Vulkan, com fallback para CPU.

%prep
%autosetup

%build
export CARGO_TARGET_DIR=target
cargo build --release --locked

%install
install -Dm755 target/release/%{name} %{buildroot}%{_bindir}/%{name}
install -Dm644 packaging/%{name}.desktop %{buildroot}%{_datadir}/applications/%{name}.desktop
install -Dm644 packaging/%{name}.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/%{name}.svg

%files
%{_bindir}/%{name}
%{_datadir}/applications/%{name}.desktop
%{_datadir}/icons/hicolor/scalable/apps/%{name}.svg

%changelog
* Tue Dec 29 2026 Cortador de Vídeo <noreply@localhost> - 0.4.1-1
- Escolha manual de codificação (GPU ou CPU) e diagnóstico quando a GPU não funciona
- Preview em maior qualidade, ajustado ao tamanho da janela

* Tue Dec 29 2026 Cortador de Vídeo <noreply@localhost> - 0.4.0-1
- Barra de ferramentas com ícones e layout que se adapta a janelas pequenas
- Recortar, girar, espelhar, resolução, volume, velocidade, repetir, estabilizar, imagem, texto e remover logo

* Tue Dec 29 2026 Cortador de Vídeo <noreply@localhost> - 0.3.0-1
- Volume e mudo no preview

* Tue Dec 29 2026 Cortador de Vídeo <noreply@localhost> - 0.2.0-1
- Áudio na reprodução do preview
- Exportar só o áudio (MP3, M4A, WAV)

* Tue Dec 29 2026 Cortador de Vídeo <noreply@localhost> - 0.1.0-1
- Primeira versão
