FROM rust:1.100-trixie AS builder
RUN rustup target add wasm32-unknown-unknown \
    && curl -fsSL https://github.com/trunk-rs/trunk/releases/download/v0.21.14/trunk-x86_64-unknown-linux-gnu.tar.gz \
    | tar -xz -C /usr/local/bin
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --locked -p server
RUN cd crates/web && trunk build --release --locked

FROM debian:trixie-slim
RUN useradd --system --uid 10001 photos && install -d -o photos /data
COPY --from=builder /src/target/release/server /usr/local/bin/photos
COPY --from=builder /src/crates/web/dist /srv/web
ENV BIND=0.0.0.0:8080 DATA_DIR=/data WEB_DIR=/srv/web
USER photos
VOLUME /data
EXPOSE 8080
CMD ["photos"]
