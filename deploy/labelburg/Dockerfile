# Printr pour étiqueteuse Brother QL, à côté de Labelburg. Compile le binaire dans l'image, sans outil
# à installer sur la machine. Depuis la racine du dépôt :
#   docker build -f deploy/labelburg/Dockerfile -t printr-labelburg:local .
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/printr /printr

FROM debian:bookworm-slim

# Barnum (horoscope hors ligne) : même commit figé que deploy/Dockerfile.
ARG BARNUM_COMMIT=203a36b664eb5cba4c5fc5e5924818bcc4a36a96
ADD https://github.com/XNinety9/Barnum/archive/${BARNUM_COMMIT}.tar.gz /tmp/barnum.tar.gz

RUN apt-get update \
    && apt-get install -y --no-install-recommends python3 tzdata ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir /opt/barnum \
    && tar -xzf /tmp/barnum.tar.gz -C /opt/barnum --strip-components=1 \
    && rm /tmp/barnum.tar.gz \
    && python3 -m compileall -q /opt/barnum \
    && groupadd --system --gid 10001 printr \
    && useradd --system --uid 10001 --gid printr --home-dir /var/lib/printr --no-create-home \
        --shell /usr/sbin/nologin printr \
    && install -d -o printr -g printr -m 0770 /var/lib/printr /var/cache/printr

COPY --from=build --chmod=755 /printr /usr/local/bin/printr
# Licences : Apache 2.0 demande de joindre LICENSE et NOTICE, la police embarquée a la sienne.
COPY LICENSE NOTICE assets/fonts/DejaVu-LICENSE.txt /usr/share/doc/printr/

ENV PRINTR_DATA_DIR=/var/lib/printr \
    PRINTR_CACHE_DIR=/var/cache/printr \
    PRINTR_LISTEN=0.0.0.0:8080 \
    PRINTR_BARNUM="python3 /opt/barnum/main.py"

USER printr
EXPOSE 8080
ENTRYPOINT ["printr"]
CMD ["serve"]
