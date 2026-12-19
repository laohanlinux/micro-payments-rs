#!/usr/bin/env bash
# Deploy the complete micro-payments-rs stack with Docker Compose.
#
#   ./scripts/deploy.sh up        build images and start infra, migrations, apps
#   ./scripts/deploy.sh down      stop the profile containers (keep data)
#   ./scripts/deploy.sh restart   restart running profile containers
#   ./scripts/deploy.sh migrate [service...]
#   ./scripts/deploy.sh status    show application containers
#   ./scripts/deploy.sh logs [service]
#   ./scripts/deploy.sh secrets   ensure local keys and mTLS certificates
#
# Common overrides: VERSION (image tag), GATEWAY_PORT (default 8080),
# INTERNAL_BIND (default 127.0.0.1), NO_BUILD=1 for `up` without rebuilding.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

SERVICES="auth gateway notification transfer wallet webhook"
command_name="${1:-up}"
if [ "$#" -gt 0 ]; then
  shift
fi

compose() {
  VERSION="${VERSION:-$(git describe --always --dirty 2>/dev/null || echo dev)}" \
    docker compose --profile app "$@"
}

require_docker() {
  command -v docker >/dev/null 2>&1 || {
    echo "deploy: docker is required" >&2
    exit 1
  }
  docker info >/dev/null 2>&1 || {
    echo "deploy: Docker daemon is not reachable" >&2
    exit 1
  }
  docker compose version >/dev/null 2>&1 || {
    echo "deploy: docker compose plugin is required" >&2
    exit 1
  }
}

wait_health() {
  local service url
  for service in auth wallet transfer webhook notification; do
    case "$service" in
      auth) url="http://127.0.0.1:8082/readyz" ;;
      wallet) url="http://127.0.0.1:8081/readyz" ;;
      transfer) url="http://127.0.0.1:8083/readyz" ;;
      webhook) url="http://127.0.0.1:8085/readyz" ;;
      notification) url="http://127.0.0.1:8084/readyz" ;;
    esac
    local attempt=0
    until curl -fsS "$url" >/dev/null 2>&1; do
      attempt=$((attempt + 1))
      if [ "$attempt" -ge 60 ]; then
        echo "deploy: $service did not become ready at $url" >&2
        compose ps
        exit 1
      fi
      sleep 1
    done
  done
  local attempt=0
  until curl -fsS "http://127.0.0.1:9080/readyz" >/dev/null 2>&1; do
    attempt=$((attempt + 1))
    if [ "$attempt" -ge 60 ]; then
      echo "deploy: gateway did not become ready at http://127.0.0.1:9080/readyz" >&2
      compose ps
      exit 1
    fi
    sleep 1
  done
  attempt=0
  until curl -fsS "http://127.0.0.1:9086/readyz" >/dev/null 2>&1; do
    attempt=$((attempt + 1))
    if [ "$attempt" -ge 60 ]; then
      echo "deploy: admin did not become ready at http://127.0.0.1:9086/readyz" >&2
      compose ps
      exit 1
    fi
    sleep 1
  done
}

case "$command_name" in
  up)
    require_docker
    "$ROOT_DIR/scripts/gen-secrets.sh" ensure
    if [ "${NO_BUILD:-0}" = 1 ]; then
      compose up -d --wait
    else
      compose up -d --build --wait
    fi
    if command -v curl >/dev/null 2>&1; then
      wait_health
    fi
    cat <<EOF
micro-payments-rs is up.

  gateway API      http://127.0.0.1:${GATEWAY_PORT:-8080}
  gateway metrics  http://127.0.0.1:9080
  admin console    http://${ADMIN_BIND:-127.0.0.1}:${ADMIN_PORT:-8090}
  admin metrics    http://127.0.0.1:9086
  mailpit          http://127.0.0.1:${MAILPIT_UI_PORT:-8025}
  jaeger           http://127.0.0.1:${JAEGER_UI_PORT:-16686}
  prometheus       http://127.0.0.1:${PROMETHEUS_PORT:-9090}
  grafana          http://127.0.0.1:${GRAFANA_PORT:-3000}

Logs: ./scripts/deploy.sh logs [service]
Stop: ./scripts/deploy.sh down
EOF
    ;;
  down)
    require_docker
    compose down
    ;;
  restart)
    require_docker
    compose restart
    ;;
  migrate)
    require_docker
    "$ROOT_DIR/scripts/gen-secrets.sh" ensure
    if [ "$#" -eq 0 ]; then
      # shellcheck disable=SC2086
      set -- $SERVICES
    fi
    compose up -d --wait postgres
    for service in "$@"; do
      case "$service" in
        auth|gateway|notification|transfer|wallet|webhook) ;;
        *)
          echo "deploy: unknown service $service" >&2
          exit 2
          ;;
      esac
      if [ "$service" = gateway ]; then
        continue
      fi
      compose build "$service"
      compose run --rm --no-deps "$service-migrate"
    done
    ;;
  status)
    require_docker
    compose ps
    ;;
  logs)
    require_docker
    if [ "$#" -gt 0 ]; then
      compose logs -f "$@"
    else
      compose logs -f
    fi
    ;;
  secrets)
    "$ROOT_DIR/scripts/gen-secrets.sh" ensure
    ;;
  *)
    echo "usage: $0 [up|down|restart|migrate [service...]|status|logs [service]|secrets]" >&2
    exit 2
    ;;
esac
