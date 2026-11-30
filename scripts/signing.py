"""Authenticode signing helpers with honest offline fallback."""

import subprocess
import time


def sign_with_timestamp(
    signtool,
    pfx_path,
    pfx_pass,
    target_path,
    timestamp_url="http://timestamp.digicert.com",
    offline=False,
):
    """Sign a PE/CAT artifact with RFC3161 timestamp (or local SHA256 signature when offline=True)."""
    if offline:
        res = subprocess.run(
            [signtool, "sign", "/f", pfx_path, "/p", pfx_pass, "/fd", "SHA256", target_path],
            capture_output=True,
            text=True,
        )
        if res.returncode == 0:
            if res.stdout:
                print(res.stdout.strip())
            return
        raise subprocess.CalledProcessError(
            res.returncode,
            [signtool, "sign", target_path],
            output=res.stdout,
            stderr=res.stderr,
        )

    tsa_candidates = []
    for url in [timestamp_url, "http://timestamp.sectigo.com", "http://rfc3161timestamp.globalsign.com/advanced"]:
        if url and url not in tsa_candidates:
            tsa_candidates.append(url)
    last_res = None
    for round_idx in range(2):
        for tsa in tsa_candidates:
            if round_idx > 0 or tsa != tsa_candidates[0]:
                time.sleep(1.5)
            res = subprocess.run(
                [signtool, "sign", "/f", pfx_path, "/p", pfx_pass, "/fd", "SHA256", "/tr", tsa, "/td", "SHA256", target_path],
                capture_output=True,
                text=True,
            )
            if res.returncode == 0:
                if res.stdout:
                    print(res.stdout.strip())
                return
            last_res = res
            print(f"[!] Timestamp attempt failed ({tsa}): {res.stderr.strip() or res.stdout.strip()}")
    raise subprocess.CalledProcessError(
        last_res.returncode if last_res else 1,
        [signtool, "sign", target_path],
        output=last_res.stdout if last_res else "",
        stderr=last_res.stderr if last_res else "",
    )
