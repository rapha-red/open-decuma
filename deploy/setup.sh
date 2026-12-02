#!/bin/sh
# Decuma on a machine of your own, with Docker Compose: checks the machine, asks four questions, writes .env, starts
# the database and the server, and gives you the one-time link that creates the first account.
# Running it again repairs the install and keeps your answers, your passwords and your data.
#
#   sh deploy/setup.sh                 asks; Enter takes the default in brackets
#   sh deploy/setup.sh --ja            takes the defaults for every question no flag answers (scripts)
#   sh deploy/setup.sh --check         only checks this machine; changes nothing
#   sh deploy/setup.sh --help          every flag
#
# Run it from a clone of the repository (compose.yaml sits next to the deploy folder). It sends no telemetry and talks
# to no service of the maintainer: Docker pulls the base images from Docker Hub, and that is all.
set -eu

settings() {
  DIR=$(cd "$(dirname "$0")/.." && pwd)
  MIN_COMPOSE=2.23
  MIN_DISK_GB=6
  MIN_MEMORY_MB=3000
  MAX_CLOCK_SKEW_S=300
  HEALTH_WAIT_S="${DECUMA_SETUP_HEALTH_WAIT_S:-300}"

  MODE=install
  JA=""
  START=yes
  ZUGANG=""
  DOMAIN=""
  ADRESSE=""
  PORT=""
  ZEITZONE=""
  ABLAGE=""
  S3_BUCKET=""
  S3_ENDPOINT=""
  S3_REGION=""
  S3_KEY=""
  SMTP=""
  SMTP_PORT=""
  SMTP_ENCRYPTION=""
  SMTP_USER=""
  SMTP_FROM=""
  EMAIL=""
  EMAIL_PORT=""
  PROJECT=""
  FAILED=0
  DOCKER_READY=""
  MEMORY_MB=""
}

say() { printf '%s\n' "$*"; }
fail() {
  printf '\n%s\n' "$*" >&2
  exit 1
}
ok() { printf '  ok    %s\n' "$*"; }
note() { printf '  note  %s\n' "$*"; }
fix() {
  printf '  FIX   %s\n' "$*"
  FAILED=$((FAILED + 1))
}

usage() {
  say "Usage: sh deploy/setup.sh [flags]"
  say ""
  say "  --check                 only check this machine; change nothing"
  say "  --ja                    take the default for every question no flag answers"
  say "  --zugang WAY            lokal (only this machine, default), heimnetz (the home network) or domain (your own"
  say "                          domain behind an HTTPS reverse proxy)"
  say "  --domain NAME           with domain: the name people open, like decuma.example.com"
  say "  --adresse IP            with heimnetz: this machine's address in the home network (default: the first one found)"
  say "  --port N                the port on this machine (default 8080)"
  say "  --zeitzone ZONE         the time zone of the days the law means (default Europe/Berlin)"
  say "  --ablage KIND           where Belege are kept: ordner (a Docker volume on this machine, default) or s3"
  say "  --s3-bucket NAME --s3-endpoint URL --s3-region REGION --s3-key KEY"
  say "                          with s3; the secret key comes from AWS_SECRET_ACCESS_KEY or a hidden prompt"
  say "  --smtp HOST|skip        an SMTP server for confirmation and reset mails, or skip (default)"
  say "  --smtp-port N --smtp-verschluesselung starttls|tls|none --smtp-user USER --smtp-from ADDRESS"
  say "                          with an SMTP host; the password comes from DECUMA_SMTP_PASSWORD or a hidden prompt"
  say "  --email DOMAIN|skip     receive Belege by e-mail at this domain (its MX record points here), or skip (default)"
  say "  --email-port N          with --email: the port on this machine that takes the mail (default 25)"
  say "  --projekt NAME          the Compose project name, the prefix of the volumes (default: the folder name); a second"
  say "                          install on this machine needs its own folder or name"
  say "  --ohne-start            write .env only; do not build or start anything"
}

parse() {
  while [ $# -gt 0 ]; do
    case "$1" in
      --check) MODE=check ;;
      --ja) JA=1 ;;
      --ohne-start) START="" ;;
      -h | --help)
        usage
        exit 0
        ;;
      --zugang | --domain | --adresse | --port | --zeitzone | --ablage | --s3-bucket | --s3-endpoint | --s3-region | \
        --s3-key | --smtp | --smtp-port | --smtp-verschluesselung | --smtp-user | --smtp-from | --email | --email-port | --projekt)
        [ $# -ge 2 ] || fail "$1 needs a value. See: sh deploy/setup.sh --help"
        case "$1" in
          --zugang) ZUGANG=$2 ;;
          --domain) DOMAIN=$2 ;;
          --adresse) ADRESSE=$2 ;;
          --port) PORT=$2 ;;
          --zeitzone) ZEITZONE=$2 ;;
          --ablage) ABLAGE=$2 ;;
          --s3-bucket) S3_BUCKET=$2 ;;
          --s3-endpoint) S3_ENDPOINT=$2 ;;
          --s3-region) S3_REGION=$2 ;;
          --s3-key) S3_KEY=$2 ;;
          --smtp) SMTP=$2 ;;
          --smtp-port) SMTP_PORT=$2 ;;
          --smtp-verschluesselung) SMTP_ENCRYPTION=$2 ;;
          --smtp-user) SMTP_USER=$2 ;;
          --smtp-from) SMTP_FROM=$2 ;;
          --email) EMAIL=$2 ;;
          --email-port) EMAIL_PORT=$2 ;;
          --projekt) PROJECT=$2 ;;
        esac
        shift
        ;;
      *) fail "Unknown flag $1. See: sh deploy/setup.sh --help" ;;
    esac
    shift
  done
}

tty_available() {
  [ -z "$JA" ] || return 1
  (exec </dev/tty) 2>/dev/null
}

compose() { (cd "$DIR" && docker compose "$@"); }

env_value() { # name: its value in .env, or nothing
  [ -r "$DIR/.env" ] || return 0
  sed -n "s/^$1=//p" "$DIR/.env" | tail -n 1
}

write_file() { # path mode, content on standard input: replaced in one step
  tmp_file=$(mktemp "$1.XXXXXX")
  cat >"$tmp_file"
  chmod "$2" "$tmp_file"
  mv "$tmp_file" "$1"
}

set_env() { # name value: that one line of .env, every other line as the person wrote it
  {
    if [ -f "$DIR/.env" ]; then grep -v "^$1=" "$DIR/.env" || true; fi
    printf '%s=%s\n' "$1" "$2"
  } | write_file "$DIR/.env" 600
}

unset_env() { # name
  if grep -q "^$1=" "$DIR/.env" 2>/dev/null; then
    { grep -v "^$1=" "$DIR/.env" || true; } | write_file "$DIR/.env" 600
  fi
}

# ask variable question default: the flag's value, else the answer at the terminal, else the default
ask() {
  eval "current=\${$1}"
  if [ -n "$current" ]; then return; fi
  answer=""
  if tty_available; then
    printf '%s [%s] ' "$2" "$3" >/dev/tty
    read -r answer </dev/tty || answer=""
  fi
  eval "$1=\${answer:-\$3}"
}

ask_secret() { # variable question: from the environment, else a hidden prompt
  eval "current=\${$1:-}"
  if [ -n "$current" ]; then return; fi
  tty_available || fail "$2: set it in the environment (${1}) when there is no terminal to ask in."
  printf '%s (hidden) ' "$2" >/dev/tty
  stty -echo </dev/tty 2>/dev/null || true
  read -r answer </dev/tty || answer=""
  stty echo </dev/tty 2>/dev/null || true
  printf '\n' >/dev/tty
  eval "$1=\$answer"
}

secret() { od -An -tx1 -N24 /dev/urandom | tr -d ' \n'; }

version_at_least() { # have want: true when have >= want (major.minor)
  printf '%s\n%s\n' "$2" "$1" | sort -t. -k1,1n -k2,2n -C
}

# The checks. Each one that fails prints one sentence saying what to fix, and none of them changes anything.

check_tools() {
  command -v curl >/dev/null 2>&1 || fix "curl isn't installed; the setup asks the server with it whether it is up. Install it (on Debian or Ubuntu: sudo apt-get install -y curl), then run this again."
}

check_docker() {
  if ! command -v docker >/dev/null 2>&1; then
    fix "Docker isn't installed. Install Docker Engine or Docker Desktop (https://docs.docker.com/engine/install/), then run this again."
    return
  fi
  server=$(docker version --format '{{.Server.Version}}' 2>/dev/null || true)
  if [ -z "$server" ]; then
    fix "Docker is installed but did not answer. Start it (sudo systemctl enable --now docker, or open Docker Desktop), or add your user to the docker group, then run this again."
    return
  fi
  compose_version=$(docker compose version --short 2>/dev/null | sed 's/^v//' || true)
  if [ -z "$compose_version" ]; then
    fix "Docker is here without its Compose plugin. Install it (on Debian or Ubuntu: sudo apt-get install -y docker-compose-plugin), then run this again."
    return
  fi
  if ! version_at_least "$compose_version" "$MIN_COMPOSE"; then
    fix "Docker Compose $compose_version is too old; Decuma needs $MIN_COMPOSE or newer. Update Docker, then run this again."
    return
  fi
  DOCKER_READY=1
  ok "Docker: $server, with Compose $compose_version"
}

existing_parent() {
  path=$1
  while [ ! -d "$path" ]; do path=$(dirname "$path"); done
  printf '%s' "$path"
}

free_gb() { df -Pk "$1" 2>/dev/null | awk 'NR == 2 { print int($4 / 1048576) }'; }

check_disk() {
  places=$DIR
  if [ -n "$DOCKER_READY" ]; then
    root=$(docker info --format '{{.DockerRootDir}}' 2>/dev/null || true)
    if [ -n "$root" ] && [ -d "$root" ]; then places="$places $root"; fi
  fi
  least=""
  for place in $places; do
    free=$(free_gb "$place")
    case "$free" in '' | *[!0-9]*) free=0 ;; esac
    if [ -z "$least" ] || [ "$free" -lt "$least" ]; then
      least=$free
      least_place=$place
    fi
  done
  if [ "$least" -ge "$MIN_DISK_GB" ]; then
    ok "free disk: $least GB"
  else
    fix "Only $least GB are free at $least_place. Building and running Decuma needs at least $MIN_DISK_GB GB: free some space, then run this again."
  fi
}

check_memory() {
  memory_mb=$(awk '/^MemTotal:/ { print int($2 / 1024) }' /proc/meminfo 2>/dev/null || true)
  case "$memory_mb" in '' | *[!0-9]*)
    note "The memory of this machine could not be read; building Decuma needs about 3 GB."
    return
    ;;
  esac
  if [ "$memory_mb" -lt "$MIN_MEMORY_MB" ]; then
    fix "This machine has $((memory_mb / 1024)) GB of memory; building Decuma needs at least 3 GB. Use a bigger machine, then run this again."
  else
    ok "memory: $((memory_mb / 1024)) GB"
  fi
  MEMORY_MB=$memory_mb
}

# The Compose project name: the flag, the shell, .env, else decuma for an install from before it was written to
# .env (its volumes are decuma_*), else the folder name. Volumes and containers carry it as their prefix.
project_name() {
  PROJECT=${PROJECT:-${COMPOSE_PROJECT_NAME:-$(env_value COMPOSE_PROJECT_NAME)}}
  if [ -z "$PROJECT" ] && [ -n "$(env_value POSTGRES_PASSWORD)" ]; then PROJECT=decuma; fi
  if [ -z "$PROJECT" ]; then
    PROJECT=$(basename "$DIR" | tr '[:upper:]' '[:lower:]' | sed 's/[^a-z0-9_-]/-/g; s/^[^a-z0-9]*//')
  fi
  PROJECT=${PROJECT:-decuma}
  case "$PROJECT" in [a-z0-9]*) ;; *) fix "--projekt $PROJECT: give lowercase letters, digits, - and _, starting with a letter or digit." ;; esac
  case "$PROJECT" in *[!a-z0-9_-]*) fix "--projekt $PROJECT: give lowercase letters, digits, - and _, starting with a letter or digit." ;; esac
}

ours_on_port() { # true when this install's server already holds the port
  [ -n "$DOCKER_READY" ] && [ -n "$(docker ps -q --filter label=com.docker.compose.project="$PROJECT" --filter "publish=$1" 2>/dev/null)" ]
}

check_port() {
  port=${PORT:-$(env_value DECUMA_PORT)}
  port=${port:-8080}
  case "$port" in '' | *[!0-9]*)
    fix "The port $port is no number. Give one like --port 8080."
    return
    ;;
  esac
  if ours_on_port "$port"; then
    ok "port $port: held by this install"
    return
  fi
  busy=""
  if command -v ss >/dev/null 2>&1; then
    [ -z "$(ss -Hltn "sport = :$port" 2>/dev/null)" ] || busy=yes
  elif curl -s -o /dev/null --max-time 3 "http://127.0.0.1:$port/"; then
    busy=yes
  fi
  if [ -n "$busy" ]; then
    fix "Port $port is already in use on this machine. Stop what uses it, or choose another one with --port 8081, then run this again."
  else
    ok "port $port: free"
  fi
}

check_clock() {
  year=$(date -u +%Y)
  if [ "$year" -lt 2026 ]; then
    fix "This machine's clock says $year. Set the clock (sudo timedatectl set-ntp true), then run this again: Decuma dates Belege, deadlines and sign-in codes by it."
    return
  fi
  if [ -n "$DOCKER_READY" ]; then
    theirs=$(docker info --format '{{.SystemTime}}' 2>/dev/null | cut -c1-19 || true)
    theirs=$(date -u -d "$theirs" +%s 2>/dev/null || true)
    case "$theirs" in '' | *[!0-9]*) theirs="" ;; esac
    if [ -n "$theirs" ]; then
      skew=$(($(date -u +%s) - theirs))
      [ "$skew" -ge 0 ] || skew=$((-skew))
      if [ "$skew" -gt "$MAX_CLOCK_SKEW_S" ]; then
        fix "Docker's clock is $((skew / 60)) minutes off this machine's (common after a laptop slept). Restart Docker (or run: wsl --shutdown on Windows), then run this again: second-factor codes would not match."
        return
      fi
    fi
  fi
  ok "clock: $(date -u '+%Y-%m-%d %H:%M') UTC"
  if command -v timedatectl >/dev/null 2>&1 && [ "$(timedatectl show -p NTPSynchronized --value 2>/dev/null || echo yes)" != yes ]; then
    note "This machine's clock is not kept in time. Run: sudo timedatectl set-ntp true"
  fi
}

check_folder() {
  if [ ! -f "$DIR/compose.yaml" ]; then
    fix "$DIR has no compose.yaml. Run this from a clone of the Decuma repository: sh deploy/setup.sh"
  elif [ ! -w "$DIR" ] || { [ -f "$DIR/.env" ] && [ ! -w "$DIR/.env" ]; }; then
    fix "This user cannot write to $DIR. Run this as the owner of the folder, then run this again."
  else
    ok "folder: $DIR"
  fi
}

check_volume() {
  [ -n "$DOCKER_READY" ] || return 0
  if [ -n "$(docker volume ls -q --filter name="^${PROJECT}_db\$" 2>/dev/null)" ] && [ -z "$(env_value POSTGRES_PASSWORD)" ]; then
    fix "The database of an earlier install of the project $PROJECT is here (Docker volume ${PROJECT}_db), but .env has lost its passwords. Put back the .env of that install from your backup, then run this again. A new, second install: give it another name with --projekt NAME."
  fi
}

check_answers() {
  case "$ZUGANG" in lokal | heimnetz | domain | "") ;; *) fix "--zugang is lokal, heimnetz or domain, not $ZUGANG." ;; esac
  case "$ABLAGE" in ordner | s3 | "") ;; *) fix "--ablage is ordner or s3, not $ABLAGE." ;; esac
  case "$EMAIL_PORT" in "" | *[!0-9]*) [ -z "$EMAIL_PORT" ] || fix "--email-port is a number, not $EMAIL_PORT." ;; esac
  DOMAIN=$(printf '%s' "$DOMAIN" | tr '[:upper:]' '[:lower:]')
  case "$DOMAIN" in
    "") ;;
    *[!a-z0-9.-]* | .* | *. | -* | *..*) fix "$DOMAIN is not a domain name. Give the name alone, like decuma.example.com, without https:// or a path." ;;
    *.*) ;;
    *) fix "$DOMAIN is not a full domain name. Give a name like decuma.example.com." ;;
  esac
}

preflight() {
  say "Checking this machine..."
  check_answers
  check_folder
  check_tools
  check_docker
  check_memory
  check_disk
  check_port
  check_clock
  check_volume
}

lan_address() {
  { ip -o -4 addr show scope global 2>/dev/null | awk '{ print $4 }' | cut -d/ -f1; hostname -I 2>/dev/null | tr ' ' '\n'; } |
    grep -E '^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.)' | head -n 1
}

questions() {
  say ""
  # A re-run keeps the earlier answers as its defaults.
  was_url=$(env_value DECUMA_PUBLIC_URL)
  was_zugang=lokal
  case "$was_url" in https://*) was_zugang=domain ;; http://127.0.0.1* | http://localhost* | "") ;; *) was_zugang=heimnetz ;; esac
  say "Way in: lokal = only this machine (127.0.0.1); heimnetz = every device of your home network, over plain http;"
  say "domain = your own domain, behind an HTTPS reverse proxy (Caddy, nginx) that you run."
  ask ZUGANG "Way in (lokal, heimnetz, domain)?" "$was_zugang"
  was_port=$(env_value DECUMA_PORT)
  PORT=${PORT:-${was_port:-8080}}
  case "$ZUGANG" in
    lokal)
      BIND=127.0.0.1
      PUBLIC_URL="http://127.0.0.1:$PORT"
      ;;
    heimnetz)
      BIND=0.0.0.0
      found=$(lan_address || true)
      was=$(printf '%s' "$was_url" | sed -n 's#^http://\([^:/]*\).*#\1#p')
      ask ADRESSE "This machine's address in the home network?" "${was:-$found}"
      [ -n "$ADRESSE" ] || fail "No address of the home network was found. Give it with --adresse 192.168.1.20."
      PUBLIC_URL="http://$ADRESSE:$PORT"
      ;;
    domain)
      BIND=127.0.0.1
      was=$(printf '%s' "$was_url" | sed -n 's#^https://\([^/]*\).*#\1#p')
      ask DOMAIN "The domain people open?" "${was:-decuma.example.com}"
      PUBLIC_URL="https://$DOMAIN"
      ;;
    *) fail "--zugang is lokal, heimnetz or domain, not $ZUGANG." ;;
  esac
  was=$(env_value DECUMA_TIME_ZONE)
  ask ZEITZONE "Zeitzone (the days the law means)?" "${was:-Europe/Berlin}"
  case "$(env_value DECUMA_STORAGE)" in s3://*) was=s3 ;; *) was=ordner ;; esac
  ask ABLAGE "Belegablage: ordner (a Docker volume here) or s3?" "$was"
  if [ "$ABLAGE" = s3 ]; then
    was=$(env_value DECUMA_STORAGE)
    ask S3_BUCKET "S3 bucket?" "${was#s3://}"
    was=$(env_value AWS_ENDPOINT_URL)
    ask S3_ENDPOINT "S3 endpoint URL?" "${was:-https://s3.eu-central-1.amazonaws.com}"
    was=$(env_value AWS_REGION)
    ask S3_REGION "S3 region?" "${was:-eu-central-1}"
    was=$(env_value AWS_ACCESS_KEY_ID)
    ask S3_KEY "S3 access key id?" "$was"
    AWS_SECRET_ACCESS_KEY=${AWS_SECRET_ACCESS_KEY:-$(env_value AWS_SECRET_ACCESS_KEY)}
    ask_secret AWS_SECRET_ACCESS_KEY "S3 secret access key"
  fi
  was=$(env_value DECUMA_SMTP_HOST)
  ask SMTP "SMTP server for mails (host name, or skip)?" "${was:-skip}"
  if [ "$SMTP" != skip ]; then
    was=$(env_value DECUMA_SMTP_PORT)
    ask SMTP_PORT "SMTP port?" "${was:-587}"
    was=$(env_value DECUMA_SMTP_ENCRYPTION)
    ask SMTP_ENCRYPTION "SMTP encryption (starttls, tls, none)?" "${was:-starttls}"
    was=$(env_value DECUMA_SMTP_USER)
    ask SMTP_USER "SMTP user (empty for none)?" "${was:--}"
    [ "$SMTP_USER" != - ] || SMTP_USER=""
    was=$(env_value DECUMA_SMTP_FROM)
    ask SMTP_FROM "Sender address of the mails?" "${was:-decuma@${DOMAIN:-example.com}}"
    if [ -n "$SMTP_USER" ]; then
      DECUMA_SMTP_PASSWORD=${DECUMA_SMTP_PASSWORD:-$(env_value DECUMA_SMTP_PASSWORD)}
      ask_secret DECUMA_SMTP_PASSWORD "SMTP password"
    fi
  fi
  say ""
  say "Belege by e-mail: Decuma can take mail for a domain whose MX record points to this machine (port 25 open)."
  was=$(env_value DECUMA_EMAIL_DOMAIN)
  ask EMAIL "Domain that receives Belege by e-mail (or skip)?" "${was:-skip}"
  if [ "$EMAIL" != skip ]; then
    was=$(env_value DECUMA_EMAIL_PORT)
    ask EMAIL_PORT "Port on this machine that takes the mail?" "${was:-25}"
  fi
}

write_settings() {
  if [ ! -f "$DIR/.env" ]; then
    write_file "$DIR/.env" 600 <<'ENV'
# Decuma's settings on this machine (https://decuma.de/en/docs/self-hosting). deploy/setup.sh sets its own lines and keeps every other
# line as you wrote it. Keep a copy of this file with your backups: the database cannot be opened without it.
ENV
  fi
  chmod 600 "$DIR/.env"
  for name in POSTGRES_PASSWORD DECUMA_OWNER_PASSWORD DECUMA_APP_PASSWORD; do
    [ -n "$(env_value "$name")" ] || set_env "$name" "$(secret)"
  done
  # The key the instance encrypts stored secrets with (webhook secrets, invitation links to copy).
  [ -n "$(env_value DECUMA_SECRET_KEY)" ] ||
    set_env DECUMA_SECRET_KEY "$(head -c 32 /dev/urandom | base64 | tr '+/' '-_' | tr -d '=\n')"
  set_env DECUMA_PUBLIC_URL "$PUBLIC_URL"
  set_env DECUMA_BIND "$BIND"
  set_env DECUMA_PORT "$PORT"
  set_env DECUMA_TIME_ZONE "$ZEITZONE"
  set_env COMPOSE_PROJECT_NAME "$PROJECT"
  # Behind the reverse proxy on this machine the instance sees its network's gateway, not the caller:
  # deploy/compose.domain.yaml fixes the subnet, and only that gateway is trusted to name the caller
  # in X-Forwarded-For (the port listens on 127.0.0.1 only); else every caller is one source for the
  # sign-in limits.
  if [ "$ZUGANG" = domain ] && [ -z "$(env_value DECUMA_TRUSTED_PROXIES)" ]; then
    set_env DECUMA_TRUSTED_PROXIES "$(env_value DECUMA_GATEWAY | grep . || echo 172.30.80.1)"
  fi
  write_email
  write_compose_file
  # A machine with less than 8 GB builds with two compile jobs, so the build does not run out of memory.
  if [ -n "$MEMORY_MB" ] && [ "$MEMORY_MB" -lt 8000 ] && [ -z "$(env_value DECUMA_BUILD_JOBS)" ]; then
    set_env DECUMA_BUILD_JOBS 2
  fi
  if [ "$ABLAGE" = s3 ]; then
    set_env DECUMA_STORAGE "s3://$S3_BUCKET"
    set_env AWS_ENDPOINT_URL "$S3_ENDPOINT"
    set_env AWS_REGION "$S3_REGION"
    set_env AWS_ACCESS_KEY_ID "$S3_KEY"
    set_env AWS_SECRET_ACCESS_KEY "$AWS_SECRET_ACCESS_KEY"
  else
    for name in DECUMA_STORAGE AWS_ENDPOINT_URL AWS_REGION AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY; do unset_env "$name"; done
  fi
  if [ "$SMTP" = skip ]; then
    for name in DECUMA_SMTP_HOST DECUMA_SMTP_PORT DECUMA_SMTP_ENCRYPTION DECUMA_SMTP_USER DECUMA_SMTP_PASSWORD DECUMA_SMTP_FROM; do
      unset_env "$name"
    done
  else
    set_env DECUMA_SMTP_HOST "$SMTP"
    set_env DECUMA_SMTP_PORT "$SMTP_PORT"
    set_env DECUMA_SMTP_ENCRYPTION "$SMTP_ENCRYPTION"
    set_env DECUMA_SMTP_FROM "$SMTP_FROM"
    if [ -n "$SMTP_USER" ]; then
      set_env DECUMA_SMTP_USER "$SMTP_USER"
      set_env DECUMA_SMTP_PASSWORD "$DECUMA_SMTP_PASSWORD"
    else
      unset_env DECUMA_SMTP_USER
      unset_env DECUMA_SMTP_PASSWORD
    fi
  fi
}

write_email() {
  if [ "$EMAIL" = skip ]; then
    for name in DECUMA_EMAIL_DOMAIN DECUMA_EMAIL_INBOUND DECUMA_EMAIL_PORT; do unset_env "$name"; done
  else
    set_env DECUMA_EMAIL_DOMAIN "$EMAIL"
    # Inside the container the unprivileged server listens on 2525; deploy/compose.email.yaml publishes it.
    set_env DECUMA_EMAIL_INBOUND 0.0.0.0:2525
    set_env DECUMA_EMAIL_PORT "$EMAIL_PORT"
  fi
}

# COMPOSE_FILE from the answers (the domain network, the e-mail receiver); a list you wrote yourself stays.
write_compose_file() {
  files=compose.yaml
  [ "$ZUGANG" != domain ] || files="$files:deploy/compose.domain.yaml"
  [ "$EMAIL" = skip ] || files="$files:deploy/compose.email.yaml"
  case "$(env_value COMPOSE_FILE)" in
    "" | compose.yaml:deploy/compose.email.yaml | compose.yaml:deploy/compose.domain.yaml | compose.yaml:deploy/compose.domain.yaml:deploy/compose.email.yaml)
      if [ "$files" = compose.yaml ]; then unset_env COMPOSE_FILE; else set_env COMPOSE_FILE "$files"; fi
      ;;
  esac
}

health() { curl -fsS --max-time 5 "http://127.0.0.1:$PORT/health" 2>/dev/null | grep -q '"status":"ok"'; }

wait_healthy() {
  waited=0
  while [ "$waited" -lt "$HEALTH_WAIT_S" ]; do
    if health; then return 0; fi
    sleep 3
    waited=$((waited + 3))
  done
  return 1
}

start_server() {
  log="$DIR/.setup.log"
  say ""
  say "Building and starting Decuma. The first build compiles it from source and takes 10 to 30 minutes;"
  say "its output goes to $log."
  if ! compose up -d --build --remove-orphans >"$log" 2>&1; then
    tail -n 30 "$log" >&2
    fail "Decuma could not be built or started (the end of $log is above). Fix that, then run this again; your data is untouched."
  fi
  wait_healthy || fail "Decuma started but did not answer on port $PORT within $HEALTH_WAIT_S seconds. Its log: docker compose logs decuma --tail 50"
}

eingerichtet() {
  curl -fsS --max-time 5 -H 'Content-Type: application/json' -d '{"payload":{}}' \
    "http://127.0.0.1:$PORT/v1/queries/installation.links" 2>/dev/null | grep -q '"eingerichtet":true'
}

finish() {
  say ""
  say "Decuma is running at $PUBLIC_URL"
  if [ "$ZUGANG" = domain ]; then
    say "Point your HTTPS reverse proxy at 127.0.0.1:$PORT. With Caddy, the whole Caddyfile is:"
    say "  $DOMAIN {"
    say "  	reverse_proxy 127.0.0.1:$PORT"
    say "  }"
  fi
  say ""
  link_command="docker compose exec decuma decuma setup-link"
  if eingerichtet; then
    say "This install has accounts already. A forgotten password, without SMTP: docker compose exec decuma decuma reset-access <e-mail>"
  elif [ -t 1 ] && tty_available; then
    # Only to a terminal: in a log, the link would let whoever reads it create the first account.
    say "To create the first account, open this one-time link in your browser. Anyone who has it can use it, once:"
    # Not piped: the command checks that its own output is a terminal.
    compose exec decuma decuma setup-link || say "The link could not be made (the reason is above). Make one with: $link_command"
  else
    say "To create the first account, make a one-time link in this folder, in a terminal, and open it in your browser:"
    say "  $link_command"
    say "(The link is not made here because this output is not a terminal: a log must not hold a link that creates an account.)"
  fi
  say ""
  say "Back up the database and the Belegablage regularly: https://decuma.de/en/docs/self-hosting/backup."
  say "Settings: $DIR/.env    Your data: the Docker volumes ${PROJECT}_db and ${PROJECT}_ablage    Run this again to repair."
}

main() {
  umask 077
  settings
  parse "$@"
  project_name
  if [ -z "$START" ]; then
    check_answers
    check_folder
  else
    preflight
  fi
  if [ "$FAILED" != 0 ]; then
    fail "This machine is not ready: fix the $FAILED line(s) marked FIX above, then run this again. Nothing was changed."
  fi
  if [ "$MODE" = check ]; then
    say ""
    say "This machine is ready for Decuma. Nothing was changed."
    return
  fi
  questions
  write_settings
  say ""
  say "Wrote $DIR/.env (readable only by you)."
  [ -n "$START" ] || return 0
  start_server
  finish
}

main "$@"
