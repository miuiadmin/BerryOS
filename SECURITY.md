# Security policy

BerryOS is an experimental microkernel operating system under active development. It is not yet a hardened system: do not rely on it to isolate untrusted workloads or to protect sensitive data.

## Supported versions

Only the default branch (`main`) and the latest release tag receive fixes.

## Reporting a vulnerability

Use GitHub's private vulnerability reporting — the **Report a vulnerability** button under the **Security** tab. If it is unavailable to you, open a minimal issue asking for a private contact instead, without exploit details.

Include the affected component (kernel, a user-space service or driver, or a build tool), the commit or tag, reproduction steps, and the observed impact. You can expect an initial response within a few days.

## Scope

In scope:

- Memory-safety or capability-isolation violations in the kernel (`kernel/`, `mm/`, `sched/`, `arch/`).
- Privilege or capability leaks across user-space services and drivers (`user/`, `drivers/`).
- Unsafe parsing of untrusted input in IPC, file-system, or network code.

Out of scope:

- Issues that require physical access to an already unlocked device.
- Denial of service that a guest can cause to itself.
- Vulnerabilities in third-party dependencies that are already tracked in the upstream RustSec database.

## Design references

The security model — every resource access goes through kernel-checked capability handles, and drivers and services run in user space — is described in the design documents under `docs/` (mostly in Chinese). Start with the [syscall ABI](docs/系统调用ABI设计-v1.0.md) and the [scheduler design](docs/调度器设计-v1.2.md).
