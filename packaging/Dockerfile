# NanoCloud container image: the static (musl) release binary on an empty
# base image. Nothing is compiled or downloaded here, so the image holds
# exactly the binary that was released, and building it needs no other
# image.
#
# The Docker workflow (.github/workflows/docker.yml) builds and pushes the
# image to Docker Hub (souvikranju/nanocloud). To build it by hand, unpack
# the Linux release archives (linux-x64, linux-arm64) so that each binary is
# at dist/docker/<arch>/nanocloud, with <arch> one of amd64, arm64, then
# build both architectures at once:
#
#   docker buildx build -f packaging/Dockerfile \
#       --platform linux/amd64,linux/arm64 \
#       -t souvikranju/nanocloud:<version> -t souvikranju/nanocloud:latest \
#       --push dist/docker
#
# Run:  docker run -d -p 8080:8080 -v nanocloud-data:/data souvikranju/nanocloud
# The setup link of the first start is in `docker logs`.

FROM scratch

# Set by buildx per platform: amd64, arm64, or arm + v7.
ARG TARGETARCH
ARG TARGETVARIANT

COPY --chmod=755 ${TARGETARCH}${TARGETVARIANT}/nanocloud /nanocloud

ENV NANOCLOUD_DATA=/data \
    NANOCLOUD_BIND=0.0.0.0 \
    NANOCLOUD_PORT=8080 \
    # Makes `nanocloud update` explain how to update a container instead
    # of replacing the binary.
    NANOCLOUD_INSTALL=docker

# The server runs unprivileged. WORKDIR creates /data owned by this user,
# and a new named volume inherits that ownership; a host directory mounted
# here must be writable by the user (or choose another one with `--user`).
# /data is also the working directory, where SQLite puts temporary files
# (the image has no /tmp).
USER 10001:10001
WORKDIR /data
VOLUME /data
EXPOSE 8080

# `nanocloud health` asks the server's /healthz (the image has no curl).
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/nanocloud", "health"]

# The server stops cleanly on SIGTERM (`docker stop`).
ENTRYPOINT ["/nanocloud"]
CMD ["serve"]
