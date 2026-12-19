# One Dockerfile for every service:
#   docker build --build-arg SERVICE=wallet -t micro-payments/wallet:dev .
# SERVICE is the binary name: auth, gateway, notification, transfer, wallet,
# or webhook.

# Stage 1 compiles every workspace binary. The toolchain stays here.
FROM rust:1.99-bookworm AS build
WORKDIR /src

COPY .cargo ./.cargo
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY services ./services
COPY tools ./tools

# One release build serves every image; Docker's layer cache shares it
# between the six service builds.
RUN cargo build --release --locked --workspace --bins

# Stage 2 contains only the selected binary, glibc, libgcc, and a non-root
# user. No shell or package manager.
FROM gcr.io/distroless/cc-debian12:nonroot
ARG SERVICE=gateway
ARG VERSION=dev
LABEL org.opencontainers.image.version=$VERSION
COPY --from=build /src/target/release/${SERVICE} /service
USER nonroot:nonroot
ENTRYPOINT ["/service"]

# The binary checks its own readiness endpoint. During startup Docker runs it
# every second, then every ten seconds.
HEALTHCHECK --interval=10s --timeout=3s --start-period=30s --start-interval=1s \
    CMD ["/service", "--healthcheck"]
