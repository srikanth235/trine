# Check the host before installing

**When** — A new server, a new workload or an upgrade that may need more space.

## Inspect

Identify the physical host, supported operating system, CPU architecture and virtualization. A cloud VM may have no KVM. A Mac asleep on battery cannot serve apps. Check power, disk longevity and a second disk or backup repository.

## Act within the request

Call `status` and `readiness`. Compare available memory and disk with the intended manifest, existing commitments and space for copies and unpacked images. Read `app_files` for size units. Run `preview` on the proposed file.

## Verify and hand off

Use `runtime`, `shared_host_kernel`, `disk_limit_enforced` and `copy_format` to explain the actual isolation and recovery options. A container shares the host kernel. Its kept folders can grow beyond the requested disk size. Allow space for a staged restore and watch the host disk. Check that the target accepts the same copy format before moving data. A VM disk and a container archive are incompatible.

On a Linux VM host, `kvm_device_accessible` checks device permissions for the app runner. A successful boot is stronger evidence. If `backup_on_server_disk` is true, check the backup mount before starting a backup. A different filesystem alone cannot prove that the physical disk is independent.

Report measured capacity separately from estimates. If the engine is unavailable use the setup skill and ask the owner for `trine doctor` results. A simulated host does not establish hardware support.
