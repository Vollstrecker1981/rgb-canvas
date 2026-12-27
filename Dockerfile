# Image für das Home-Assistant-Add-on: nur der Dienst, ohne Oberfläche.
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
ARG GITHUB_SHA
RUN cargo build --release --locked --no-default-features --bin rgb-canvasd

FROM debian:bookworm-slim
COPY --from=build /src/target/release/rgb-canvasd /usr/bin/rgb-canvasd
ARG VERSION=0
LABEL io.hass.version="$VERSION" io.hass.type="app" io.hass.arch="amd64" \
      org.opencontainers.image.source="https://github.com/Vollstrecker1981/rgb-canvas"
CMD ["/usr/bin/rgb-canvasd"]
