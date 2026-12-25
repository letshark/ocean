# Security policy

## Supported versions

Ocean is before 1.0. Security fixes go into the newest `0.y` release
line only, as a new patch release. Older lines get no fixes: upgrade to
the newest.

| Version | Fixes |
| --- | --- |
| 0.1.x | Yes |

This covers the `letshark/ocean` Composer package, `sea`, `ocean-runtime`
and the images at `ghcr.io/letshark/ocean`.

## Reporting a vulnerability

Report it privately through GitHub: open the repository's **Security**
tab and choose **Report a vulnerability**. Do not open a public issue,
pull request or discussion for it.

Include what you can of:
- the version, and the image tag or `sea --version` output;
- what an attacker can do, and what they need first;
- the steps or a small application that shows it.

The report stays private between you and the maintainers until a fix is
released. The fix's advisory credits you unless you ask otherwise.

## Verifying the images

Every published image carries a build provenance attestation from the
release workflow. To check that an image was built by this repository:

```sh
gh attestation verify oci://ghcr.io/letshark/ocean:0.1.1 --repo Letshark/ocean
```
