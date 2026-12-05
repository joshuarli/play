FROM ghcr.io/joshuarli/musl-toolchain@sha256:5f6f992eb3c671fde7f41bdd93b07da10ba96bb5a476d99544ad21d6f0dfe9f7 AS rust
FROM oci.17166969.xyz/fleet/alpine@sha256:18e8d8bac0133eb0e38c6c29bf0ec278fab454b3af55de7326ef5b7afbddb793 AS base

FROM base AS graphics-headers
WORKDIR /sdk
RUN apk update && apk fetch glib-dev harfbuzz-dev libva-dev && apk extract ./*.apk

FROM base
ADD --checksum=sha256:720a05ea4b6dbac75d19bb8fd9540e5083a429f0023aeb2bb08f19f97a1eb8dd https://mirror.17166969.xyz/current/alpine/keys/stuff-078fd572.rsa.pub /etc/apk/keys/stuff-078fd572.rsa.pub
COPY --from=oci.17166969.xyz/owned-tools@sha256:17b15658eaa48a259182d74f7b3cef5269a3f706f88a29ac07ce511db32ede1e /opt/laputa /opt/laputa
ENV PATH=/opt/laputa/cpython/bin:$PATH:/opt/laputa/bin

RUN apk add --no-cache --repository=https://mirror.17166969.xyz/current/alpine/v3.24/main --repository=https://mirror.17166969.xyz/current/alpine/v3.24/community \
        bash=5.3.9-r1 build-base=0.5-r4 pkgconf=2.5.1-r0 aws-lc=5.0.0-r3 \
        linux-headers=7.0.0-r1 curl=8.23.0-r0 xz=5.8.4-r0 bzip2 tar=1.35-r5 perl=5.42.3-r0 patchelf file=5.47-r2 \
        util-linux coreutils=9.11-r0 findutils diffutils time \
        wayland-dev wayland-protocols alsa-lib-dev \
        vulkan-loader-dev vulkan-headers \
        mesa-vulkan-swrast weston weston-backend-headless weston-clients weston-shell-desktop font-dejavu fontconfig \
        libva libdrm-dev mesa-va-gallium libva-utils \
        harfbuzz freetype-dev graphite2-dev pcre2-dev \
        font-noto font-noto-arabic font-noto-hebrew font-noto-devanagari font-noto-thai \
        font-noto-cjk font-noto-emoji

COPY --from=graphics-headers /sdk/usr/lib/pkgconfig/glib-2.0.pc /sdk/usr/lib/pkgconfig/harfbuzz.pc /sdk/usr/lib/pkgconfig/libva.pc /usr/lib/pkgconfig/
COPY --from=graphics-headers /sdk/usr/include/harfbuzz /usr/include/harfbuzz
COPY --from=graphics-headers /sdk/usr/include/va /usr/include/va
RUN ln -s libharfbuzz.so.0 /usr/lib/libharfbuzz.so && ln -s libva.so.2 /usr/lib/libva.so

RUN archive=ffmpeg-fixtures-9.0.2-x86_64-unknown-linux-musl.tar.xz \
 && curl -fsSL --retry 3 "https://github.com/laputa-systems/ffmpeg-build/releases/download/release-ac29c7720327f7dee4ed4677ce8421673fcc3563/$archive" -o "/tmp/$archive" \
 && echo "87e2bab4b54d2454ff34b9ac501cb2a4b53a2c7744538b46b114322db2f273d9  /tmp/$archive" | sha256sum -c - \
 && mkdir -p /opt/ffmpeg-fixtures \
 && tar -xJf "/tmp/$archive" -C /opt/ffmpeg-fixtures --strip-components=1 \
 && rm "/tmp/$archive"

ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/ffmpeg-fixtures/bin:/opt/cargo/bin:$PATH
COPY --from=rust /root/.rustup /opt/rustup
COPY --from=rust /root/.cargo/bin /opt/cargo/bin

COPY rust-toolchain.toml /tmp/rust-toolchain.toml
RUN channel="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' /tmp/rust-toolchain.toml)" \
 && test "$(rustup default | cut -d' ' -f1)" = "$channel-$(rustc --print host-tuple)" \
 && rustup component list --installed | rg -x rust-src \
 && rustup component list --installed | rg -x "clippy-$(rustc --print host-tuple)" \
 && rm /tmp/rust-toolchain.toml

WORKDIR /work
