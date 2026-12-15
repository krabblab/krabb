#!/bin/sh
# Succeeds only while the daemon runs, for the image's health check and Kubernetes probes.
# `krabb status` itself succeeds either way, because a stopped daemon is a valid answer.

krabb status --json | grep -Eq '"daemon": *"running"'
