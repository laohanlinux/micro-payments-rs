# One Dockerfile for every service:
#   docker build --build-arg SERVICE=wallet -t micro-payments/wallet:dev .
# SERVICE is the binary name: admin, auth, gateway, notification, transfer,
# wallet, or webhook.

# Stage 1 builds the admin web frontend.
FROM node:22-bookworm-slim AS web
WORKDIR /src/web/admin
COPY web/admin/package.json web/admin/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/admin/ ./
COPY contracts /src/contracts
RUN npm run build

# Stage 2 compiles every workspace binary. The toolchain stays here.
FROM rust:1.99-bookworm AS build
WORKDIR /src

COPY .cargo ./.cargo
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY contracts ./contracts
COPY services ./services
COPY tools ./tools

# One release build serves every image; Docker's layer cache shares it
# between the service builds.
RUN cargo build --release --locked --workspace --bins

# Stage 3 contains the selected binary, the built admin frontend, glibc,
# libgcc, and a non-root user. No shell or package manager.
FROM gcr.io/distroless/cc-debian12:nonroot
ARG SERVICE=gateway
ARG VERSION=dev
LABEL org.opencontainers.image.version=$VERSION
COPY --from=build /src/target/release/${SERVICE} /service
COPY --from=web /src/web/admin/dist /web/admin/dist
USER nonroot:nonroot
ENTRYPOINT ["/service"]

# The binary checks its own readiness endpoint. During startup Docker runs it
# every second, then every ten seconds.
HEALTHCHECK --interval=10s --timeout=3s --start-period=30s --start-interval=1s \
    CMD ["/service", "--healthcheck"]
