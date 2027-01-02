FROM ubuntu:24.04
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    python3 tesseract-ocr xvfb xauth xdotool ffmpeg git fonts-dejavu-core fonts-inter fonts-jetbrains-mono \
    libvulkan1 mesa-vulkan-drivers libxkbcommon-x11-0 libx11-xcb1 libfreetype6 libfontconfig1 \
    && rm -rf /var/lib/apt/lists/*
