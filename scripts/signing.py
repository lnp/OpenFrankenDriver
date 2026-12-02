"""Authenticode signing and PFX/CER certificate resolution helpers."""

import os
import subprocess
import sys
import time


def verify_authenticode_thumbprint(target_file, cer_path):
    """Verify via PowerShell that target_file Authenticode signer matches cer_path and is valid."""
    t_q = os.path.abspath(target_file).replace("'", "''")
    c_q = os.path.abspath(cer_path).replace("'", "''")
    ps = (
        f"$cer = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2('{c_q}'); "
        f"$sig = Get-AuthenticodeSignature -FilePath '{t_q}'; "
        "if (-not $sig.SignerCertificate) { throw 'No Authenticode signer certificate' }; "
        "if ($sig.Status -eq 'HashMismatch' -or $sig.Status -eq 'NotSigned') { throw \"Invalid signature status: $($sig.Status)\" }; "
        "if ($sig.SignerCertificate.Thumbprint -ne $cer.Thumbprint) { throw \"Signer thumbprint mismatch: $($sig.SignerCertificate.Thumbprint) != $($cer.Thumbprint)\" }"
    )
    res = subprocess.run(["powershell", "-NoProfile", "-Command", ps], capture_output=True, text=True)
    if res.returncode != 0:
        raise RuntimeError((res.stderr or res.stdout or "Authenticode thumbprint check failed").strip())


def resolve_signing_certs(repo_dir, pfx_arg=None, pfx_pass="1234"):
    """Resolve PFX/CER or automatically create certs/OpenFrankenDriver.{pfx,cer} via create_cert.ps1."""
    if pfx_arg:
        if not os.path.isfile(pfx_arg):
            sys.exit(f"[-] Error: Signing PFX specified via --pfx was not found: {pfx_arg}")
        pfx_path = pfx_arg
    else:
        default_pfx = os.path.join(repo_dir, "certs", "OpenFrankenDriver.pfx")
        legacy_pfx = os.path.join(os.path.dirname(repo_dir), "FrankenDriver_Local.pfx")
        if os.path.isfile(default_pfx):
            pfx_path = default_pfx
        elif os.path.isfile(legacy_pfx):
            pfx_path = legacy_pfx
        else:
            cert_script = os.path.join(repo_dir, "scripts", "create_cert.ps1")
            if not os.path.isfile(cert_script):
                sys.exit("[-] Error: Signing PFX not found and scripts/create_cert.ps1 is missing.")
            print("[*] Signing certificate not found. Generating local code-signing certificate...")
            subprocess.run(
                [
                    "powershell",
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                    cert_script,
                    "-OutputDir",
                    os.path.join(repo_dir, "certs"),
                    "-Password",
                    pfx_pass,
                ],
                check=True,
            )
            pfx_path = default_pfx

    pfx_path = os.path.abspath(pfx_path)
    cer_path = os.path.abspath(os.path.splitext(pfx_path)[0] + ".cer")
    pfx_q = pfx_path.replace("'", "''")
    pass_q = pfx_pass.replace("'", "''")
    if os.path.isfile(cer_path):
        cer_q = cer_path.replace("'", "''")
        ps_chk = (
            f"$p = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2('{pfx_q}', '{pass_q}'); "
            f"$c = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2('{cer_q}'); "
            "if ($p.Thumbprint -ne $c.Thumbprint) { throw \"Certificate thumbprint mismatch: $($p.Thumbprint) != $($c.Thumbprint)\" }"
        )
        res_chk = subprocess.run(["powershell", "-NoProfile", "-Command", ps_chk], capture_output=True, text=True)
        if res_chk.returncode != 0:
            raise RuntimeError(
                f"Signing certificate {cer_path} does not match {pfx_path}: {(res_chk.stderr or res_chk.stdout).strip()}"
            )
    else:
        cache_certs = os.path.join(repo_dir, "build_cache", "certs")
        os.makedirs(cache_certs, exist_ok=True)
        exported_cer = os.path.join(cache_certs, os.path.splitext(os.path.basename(pfx_path))[0] + ".cer")
        exp_q = exported_cer.replace("'", "''")
        ps_export = (
            f"$c = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2('{pfx_q}', '{pass_q}'); "
            f"[System.IO.File]::WriteAllBytes('{exp_q}', $c.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Cert))"
        )
        subprocess.run(["powershell", "-NoProfile", "-Command", ps_export], check=True)
        cer_path = exported_cer

    return pfx_path, cer_path


def sign_with_timestamp(
    signtool,
    pfx_path,
    pfx_pass,
    target_path,
    timestamp_url="http://timestamp.digicert.com",
    offline=False,
):
    """Sign a PE/CAT artifact with RFC3161 timestamp (or local SHA256 signature when offline=True)."""
    pass_args = ["/p", pfx_pass] if pfx_pass else []
    if offline:
        res = subprocess.run(
            [signtool, "sign", "/f", pfx_path, *pass_args, "/fd", "SHA256", target_path],
            capture_output=True,
            text=True,
            timeout=60,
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
            try:
                res = subprocess.run(
                    [signtool, "sign", "/f", pfx_path, *pass_args, "/fd", "SHA256", "/tr", tsa, "/td", "SHA256", target_path],
                    capture_output=True,
                    text=True,
                    timeout=60,
                )
            except subprocess.TimeoutExpired:
                print(f"[!] Timestamp attempt timed out ({tsa})")
                continue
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
