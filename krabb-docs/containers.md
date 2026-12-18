# Containers

Run Krabb in a container with Docker, Podman, Docker Compose, or Kubernetes. This guide
covers the official image, where your data and keys go, health checks, and how to upgrade,
back up, and read logs.

## Table Of Contents

- [The Image](#the-image)
- [Docker Compose](#docker-compose)
- [Docker And Podman](#docker-and-podman)
- [Podman Quadlet](#podman-quadlet)
- [Kubernetes](#kubernetes)
- [Secrets](#secrets)
- [Ports](#ports)
- [Health And Stopping](#health-and-stopping)
- [Upgrade, Back Up, And Logs](#upgrade-back-up-and-logs)

## The Image

`ghcr.io/krabblab/krabb` holds the `krabb` CLI and the daemon on Debian slim, for amd64 and
arm64. It carries no plugins: the ones you install live in the home, so they survive
upgrades.

| Property | Value |
| --- | --- |
| User | `krabb`, UID and GID `10001`, never root. |
| Root filesystem | Works read-only. Only `/data` and `/tmp` need to be writable. |
| Home | `/data`, a volume. |
| Build | Reproducible, from a pinned base and pinned packages. |

Tags follow the install [channels](installation.md):

| Tag | What It Holds |
| --- | --- |
| `stable`, `latest` | The newest stable release. |
| `unstable` | The newest release, pre-releases included. |
| `0.2.0`, `0.2` | One release, or the newest patch of one minor. |
| `main`, `next` | The newest build of the `main` or `next` branch. |

## Docker Compose

1. Download the Compose file into a new folder.

   ```sh
   mkdir krabb && cd krabb
   curl -fsSLO https://github.com/krabblab/krabb/releases/latest/download/compose.yaml
   ```

2. Start Krabb.

   ```sh
   docker compose up -d
   ```

3. Set it up: pick a provider, a preset, and a channel. Skip the service step, since the
   container already runs Krabb in the background.

   ```sh
   docker compose exec krabb krabb init home provider preset hatch channel
   ```

4. Restart it, so the daemon loads the plugins you installed.

   ```sh
   docker compose restart krabb
   ```

Keys can also come from a `krabb.env` file next to `compose.yaml`, as [Secrets](#secrets)
shows. Set `KRABB_IMAGE` to pin a version, such as `ghcr.io/krabblab/krabb:0.2.0`.

## Docker And Podman

The same setup works without Compose. Give the container a named volume for its home, a
read-only root, and a `/tmp` of its own.

```sh
docker run -d --name krabb --read-only --tmpfs /tmp -v krabb-home:/data \
    --cap-drop ALL --security-opt no-new-privileges \
    --stop-timeout 60 --restart unless-stopped ghcr.io/krabblab/krabb:stable
docker exec -it krabb krabb init home provider preset hatch channel
docker restart krabb
```

Podman takes the same arguments: replace `docker` with `podman`. Podman runs rootless by
default, so no part of Krabb or its container runs as root on the host.

> [!IMPORTANT]
> A bind mount, such as `-v ./home:/data`, must be writable by UID `10001`. A named volume
> needs nothing, because it starts with the image's ownership.

## Podman Quadlet

A quadlet lets systemd start Krabb at boot and restart it when it fails.

1. Copy the quadlet into your user's systemd folder.

   ```sh
   mkdir -p ~/.config/containers/systemd
   curl -fsSL -o ~/.config/containers/systemd/krabb.container \
       https://github.com/krabblab/krabb/releases/latest/download/krabb.container
   ```

2. Start it.

   ```sh
   systemctl --user daemon-reload
   systemctl --user start krabb
   ```

3. Set Krabb up, then restart it.

   ```sh
   podman exec -it krabb krabb init home provider preset hatch channel
   systemctl --user restart krabb
   ```

Keys come from Podman secrets, which the quadlet names, as [Secrets](#secrets) shows. To keep
Krabb running after you log out, run `loginctl enable-linger`.

## Kubernetes

The Helm chart runs one daemon as a StatefulSet, with its home on a persistent volume.

```sh
kubectl create secret generic krabb-keys \
    --from-literal=KRABB_OPENAI_KEY=<key> --from-literal=KRABB_TELEGRAM_TOKEN=<token>
helm install krabb oci://ghcr.io/krabblab/krabb/charts/krabb --set existingSecret=krabb-keys
kubectl exec -it krabb-0 -- krabb init home provider preset hatch channel
kubectl rollout restart statefulset/krabb
```

| Setting | Default | Effect |
| --- | --- | --- |
| `existingSecret` | none | A Secret whose keys become environment variables. |
| `env` | none | Settings that are not secret, by name. |
| `persistence.size` | `2Gi` | The size of the home volume. |
| `persistence.storageClass` | the cluster's default | Where the home volume lives. |
| `ingress.enabled` | `false` | Routes outside traffic to the webhook ports. |
| `image.tag` | the chart's release | The image tag to run. |

> [!WARNING]
> Two daemons on one home corrupt it, so the chart always runs one replica and refuses any
> other count. Install the chart again under another name for a second home.

## Secrets

Keys never belong in the image or in a file you commit. Give each one as an environment
variable named in the plugin's manifest, such as `KRABB_OPENAI_KEY` or `KRABB_TELEGRAM_TOKEN`.

| Where It Runs | How To Give A Key |
| --- | --- |
| Docker Compose | One `NAME=value` per line in `krabb.env` beside `compose.yaml`, readable by you only. |
| Docker or Podman | A file mounted into the container, named by `KRABB_<NAME>_FILE`. |
| Podman quadlet | A Podman secret, named in the quadlet's `Secret=` line. |
| Kubernetes | A Secret, named by `existingSecret`. |

A `KRABB_<NAME>_FILE` variable reads the key from a file, so Docker and Podman secrets work
as they do for other images. Every `krabb` command in the container reads it, including one
you start with `docker exec`.

```sh
docker run -d --name krabb --read-only --tmpfs /tmp -v krabb-home:/data \
    --cap-drop ALL --security-opt no-new-privileges \
    -v ./telegram-token:/run/secrets/telegram:ro \
    -e KRABB_TELEGRAM_TOKEN_FILE=/run/secrets/telegram ghcr.io/krabblab/krabb:stable
```

Keys you enter in `krabb init` are stored encrypted in the home, with their key file beside
them, because a container has no system keyring.

## Ports

Most channels, such as Telegram and Discord, connect out and need no port. WhatsApp and
LINE receive [webhooks](webhooks.md), so inside the container they listen on every interface,
on `8787` and `8791`.

The Compose file and the quadlet publish them on the host's loopback only, so nothing is
reachable from other machines until you choose. Put a reverse proxy with HTTPS in front, or
publish a port openly when you need to, such as `8787:8787` instead of `127.0.0.1:8787:8787`.
The Helm chart keeps them inside the cluster unless you turn on `ingress.enabled`.

## Health And Stopping

- **Health.** `krabb-health` succeeds while the daemon runs. The image's health
  check, the quadlet, and the chart's probes all use it.
- **Stopping.** The daemon finishes its work and stops its plugins when the container stops.
  Give it up to 60 seconds, as the Compose file, the quadlet, and the chart do.
- **Child processes.** Commands Krabb starts are reaped by `tini`, so none are left behind.

## Upgrade, Back Up, And Logs

- **Upgrade** by pulling the new image and starting it again. The image owns Krabb's
  binaries, so `krabb update` names this command instead of updating, and scheduled updates
  only report new releases.

  ```sh
  docker compose pull && docker compose up -d
  ```

  The quadlet follows its tag on its own once you run
  `systemctl --user enable --now podman-auto-update.timer`.

- **Back up** with Krabb's own backup, which stays inside the home volume. Copy it out to keep
  it elsewhere.

  ```sh
  docker compose exec krabb krabb backup create
  docker compose cp krabb:/data/backups ./backups
  ```

- **Logs** go to the container's output and to `logs/` in the home.

  ```sh
  docker compose logs -f krabb
  ```
