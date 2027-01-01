# The system of a Linux machine (LNX-40). `build.sh` turns it into a disk.
#
# All of it is Ubuntu's own packages and GitHub's runner. The kernel is Ubuntu's for virtual machines.
FROM ubuntu:24.04

ARG RUNNER_VERSION
ARG RUNNER_SHA256
ENV DEBIAN_FRONTEND=noninteractive

# No service is started while packages are installed.
RUN printf '#!/bin/sh\nexit 101\n' > /usr/sbin/policy-rc.d && chmod +x /usr/sbin/policy-rc.d \
 && apt-get update && apt-get dist-upgrade -y \
 && apt-get install -y --no-install-recommends \
      systemd systemd-sysv systemd-resolved- dbus udev kmod initramfs-tools linux-image-virtual \
      iproute2 iptables nftables ca-certificates e2fsprogs procps sudo tzdata locales \
      docker.io docker-buildx docker-compose-v2 \
      git git-lfs openssh-client gnupg curl wget jq file rsync \
      tar gzip bzip2 xz-utils zstd zip unzip \
      build-essential pkg-config python3 python3-venv python3-pip \
      libicu74 libssl3t64 zlib1g libkrb5-3 liblttng-ust1t64 \
 && rm /usr/sbin/policy-rc.d \
 && locale-gen C.UTF-8 \
 && apt-get clean && rm -rf /var/lib/apt/lists/* /var/log/*.log /var/cache/debconf/*-old

RUN useradd --create-home --uid 1001 --shell /bin/bash --groups docker,sudo runner \
 && echo 'runner ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/runner && chmod 440 /etc/sudoers.d/runner \
 && mkdir -p /opt/hostedtoolcache && chown runner:runner /opt/hostedtoolcache

RUN mkdir /opt/runner && cd /opt/runner \
 && curl -fsSLo runner.tar.gz "https://github.com/actions/runner/releases/download/v${RUNNER_VERSION}/actions-runner-linux-arm64-${RUNNER_VERSION}.tar.gz" \
 && echo "${RUNNER_SHA256}  runner.tar.gz" | sha256sum --check --strict \
 && tar xzf runner.tar.gz && rm runner.tar.gz && chown -R runner:runner /opt/runner

COPY files/ /

RUN chmod 755 /usr/local/sbin/fartlek-settings \
 && systemctl enable systemd-networkd docker fartlek-settings fartlek-runner \
 && systemctl set-default multi-user.target \
 && systemctl mask getty.target serial-getty@hvc0.service console-getty.service \
      systemd-networkd-wait-online.service apt-daily.timer apt-daily-upgrade.timer \
      motd-news.timer e2scrub_all.timer fstrim.timer dpkg-db-backup.timer logrotate.timer \
 && rm -f /etc/machine-id && touch /etc/machine-id
