"""Authenticode signing and PFX/CER certificate resolution helpers."""

import base64
import hashlib
import json
import os
import subprocess
import sys
import time


def cer_sha1_hex(cer_path):
    """Return uppercase SHA-1 thumbprint of a DER or PEM .cer X.509 file."""
    with open(cer_path, "rb") as f:
        raw = f.read()
    if b"-----BEGIN CERTIFICATE-----" in raw:
        txt = raw.decode("ascii", errors="ignore")
        b64_lines = [ln.strip() for ln in txt.splitlines() if ln.strip() and not ln.strip().startswith("-----")]
        der = base64.b64decode("".join(b64_lines))
    else:
        der = raw
    return hashlib.sha1(der).hexdigest().upper()


def verify_authenticode_thumbprint(target_file, cer_path):
    """Verify via PowerShell that target_file Authenticode signer matches cer_path and is valid."""
    t_q = os.path.abspath(target_file).replace("'", "''")
    c_q = os.path.abspath(cer_path).replace("'", "''")
    ps = (
        f"$cer = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2('{c_q}'); "
        f"$sig = Get-AuthenticodeSignature -FilePath '{t_q}'; "
        "if (-not $sig.SignerCertificate) { throw 'No Authenticode signer certificate' }; "
        "$msg = [string]$sig.StatusMessage; "
        "$untrustedRoot = ($sig.Status -eq 'UnknownError') -and ($msg -match '0x800b0109|not trusted|root certificate|доверен|корнев'); "
        "if ($sig.Status -ne 'Valid' -and -not $untrustedRoot) { throw \"Invalid signature status: $($sig.Status) ($msg)\" }; "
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
    cache_certs = os.path.join(repo_dir, "build_cache", "certs")
    stamp_path = os.path.join(cache_certs, f"{os.path.splitext(os.path.basename(pfx_path))[0]}.verified.json")
    pass_digest = hashlib.sha256(pfx_pass.encode("utf-8")).hexdigest()
    pfx_st = os.stat(pfx_path)

    if os.path.isfile(cer_path):
        cer_st = os.stat(cer_path)
        cer_fp = cer_sha1_hex(cer_path)
        if os.path.isfile(stamp_path):
            try:
                with open(stamp_path, "r", encoding="utf-8") as sf:
                    cached = json.load(sf)
                if (
                    cached.get("pfx_path") == os.path.normcase(pfx_path)
                    and cached.get("pfx_size") == pfx_st.st_size
                    and cached.get("pfx_mtime_ns") == pfx_st.st_mtime_ns
                    and cached.get("cer_path") == os.path.normcase(cer_path)
                    and cached.get("cer_size") == cer_st.st_size
                    and cached.get("cer_mtime_ns") == cer_st.st_mtime_ns
                    and cached.get("cer_sha1") == cer_fp
                    and cached.get("pass_sha256") == pass_digest
                ):
                    return pfx_path, cer_path
            except Exception:
                pass

        pfx_q = pfx_path.replace("'", "''")
        cer_q = cer_path.replace("'", "''")
        ps_env = {**os.environ, "OFD_PFX_PASS": pfx_pass}
        ps_chk = (
            f"$p = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2('{pfx_q}', $env:OFD_PFX_PASS); "
            f"$c = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2('{cer_q}'); "
            "if ($p.Thumbprint -ne $c.Thumbprint) { throw \"Certificate thumbprint mismatch: $($p.Thumbprint) != $($c.Thumbprint)\" }"
        )
        res_chk = subprocess.run(["powershell", "-NoProfile", "-Command", ps_chk], capture_output=True, text=True, env=ps_env)
        if res_chk.returncode != 0:
            raise RuntimeError(
                f"Signing certificate {cer_path} does not match {pfx_path}: {(res_chk.stderr or res_chk.stdout).strip()}"
            )
        if os.path.isdir(os.path.join(repo_dir, "build_cache")) or os.path.isfile(os.path.join(repo_dir, "data", "build_profile.json")):
            try:
                os.makedirs(cache_certs, exist_ok=True)
                with open(stamp_path, "w", encoding="utf-8") as sf:
                    json.dump(
                        {
                            "pfx_path": os.path.normcase(pfx_path),
                            "pfx_size": pfx_st.st_size,
                            "pfx_mtime_ns": pfx_st.st_mtime_ns,
                            "cer_path": os.path.normcase(cer_path),
                            "cer_size": cer_st.st_size,
                            "cer_mtime_ns": cer_st.st_mtime_ns,
                            "cer_sha1": cer_fp,
                            "pass_sha256": pass_digest,
                        },
                        sf,
                    )
            except OSError:
                pass
    else:
        pfx_q = pfx_path.replace("'", "''")
        os.makedirs(cache_certs, exist_ok=True)
        exported_cer = os.path.join(cache_certs, os.path.splitext(os.path.basename(pfx_path))[0] + ".cer")
        exp_q = exported_cer.replace("'", "''")
        ps_env = {**os.environ, "OFD_PFX_PASS": pfx_pass}
        ps_export = (
            f"$c = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2('{pfx_q}', $env:OFD_PFX_PASS); "
            f"[System.IO.File]::WriteAllBytes('{exp_q}', $c.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Cert))"
        )
        res_exp = subprocess.run(["powershell", "-NoProfile", "-Command", ps_export], capture_output=True, text=True, env=ps_env)
        if res_exp.returncode != 0:
            raise RuntimeError(
                f"Failed exporting certificate from {pfx_path}: {(res_exp.stderr or res_exp.stdout).strip()}"
            )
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
        detail = (res.stderr or "").strip() or (res.stdout or "").strip()
        if detail:
            print(f"[!] Offline signing failed ({target_path}): {detail}")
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
