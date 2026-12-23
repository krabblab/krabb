# Technical Handbook

How Krabb is built, extended, and released. The [product guides](../krabb-docs/README.md)
cover installing and using it.

## Table Of Contents

- [How It Works](#how-it-works)
- [Extend It](#extend-it)
- [Contribute](#contribute)
- [Release And Operate](#release-and-operate)

## How It Works

| Page | Read It To |
| --- | --- |
| [Architecture](architecture.md) | Learn the process boundaries, the turn flow, and the JSON-RPC protocol. |
| [Runtime](runtime.md) | Follow events, inference admission, delivery, leases, recovery, and limits. |
| [Task IPC](ipc.md) | Use the local daemon methods for request recovery and task control. |
| [Home Migrations](migrations.md) | Understand schema steps, the migration journal, and recovery. |

## Extend It

| Page | Read It To |
| --- | --- |
| [Plugin Development](plugins.md) | Write a plugin: manifests, sources, permissions, requests, and composition. |

## Contribute

| Page | Read It To |
| --- | --- |
| [Engineering Principles](principles.md) | Learn the architecture, delivery, and verification rules. |
| [Development](development.md) | Run formatting, coverage, CI, and the repository scripts. |
| [Hardcoded Behavior](hardcoded.md) | See which limits, defaults, and texts are fixed, and which could become settings. |
| [Engineering Loops](loops.md) | Use independent review, security hardening, test-gap, and flaky-test loops. |

## Release And Operate

| Page | Read It To |
| --- | --- |
| [Release](release.md) | Package, check, and publish Krabb and its plugins. |
| [Reproducible Builds](reproducible-builds.md) | Follow the plan for rebuilding a release and comparing the bytes. |
| [Unattended Provisioning](provisioning.md) | Set Krabb up from a script, from install to service. |
| [Functional Test Matrix](../FUNCTIONAL.md) | See the tested crates and plugins across platforms. |
| [Deprecations](../DEPRECATIONS.md) | See how old interfaces and saved data retire, and what is pending. |
