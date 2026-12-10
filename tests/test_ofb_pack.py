import os
import sys
import tempfile
import unittest

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPTS_DIR = os.path.join(REPO_ROOT, "scripts")
if SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, SCRIPTS_DIR)

import ofb_pack  # noqa: E402


class TestOfbPack(unittest.TestCase):
    def test_group_classification_and_chunk_isolation(self):
        self.assertEqual(ofb_pack.DEFAULT_CHUNK_SIZE, 32 * 1024 * 1024)
        self.assertEqual(ofb_pack.DEFAULT_BROTLI_LGWIN, 24)
        self.assertEqual(ofb_pack.classify_group("Showcase/package_meta.json"), ofb_pack.GROUP_BOOTSTRAP)
        self.assertEqual(ofb_pack.classify_group("FrankenDriver/FrankenDriver.cer"), ofb_pack.GROUP_CORE)
        self.assertEqual(ofb_pack.classify_group("PhysX/physx_manifest.json"), ofb_pack.GROUP_PHYSX)
        self.assertEqual(ofb_pack.classify_group("uninstaller.exe"), ofb_pack.GROUP_CORE)
        self.assertEqual(ofb_pack.classify_group("Display.Driver/nv_dispi.inf"), ofb_pack.GROUP_CORE)
        self.assertEqual(ofb_pack.classify_group("PhysX/PhysXCore.dll"), ofb_pack.GROUP_PHYSX)
        self.assertEqual(ofb_pack.classify_group("MSVCRT/vc_redist.x64.exe"), ofb_pack.GROUP_VCPP)

        with tempfile.TemporaryDirectory(prefix="ofd_test_ofb_") as td:
            src = os.path.join(td, "src")
            big_core = (b"NV_CORE_CHUNK_SPLIT_" * 150)  # 3000 bytes -> splits across 3 chunks when chunk_size=1024
            empty_core = b""
            for rel, content in [
                ("Showcase/package_meta.json", b'{"driver_version":"621.47"}' * 50),
                ("uninstaller.exe", b"MZ" + b"U" * 8192),
                ("Display.Driver/nv_dispi.inf", b"[Version]\r\n" * 200),
                ("Display.Driver/empty.txt", empty_core),
                ("Display.Driver/big_core.dll", big_core),
                ("PhysX/PhysXCore.dll", b"PX" * 4096),
                ("MSVCRT/vc_redist.x64.exe", b"VC" * 4096),
            ]:
                fp = os.path.join(src, rel.replace("/", "\\"))
                os.makedirs(os.path.dirname(fp), exist_ok=True)
                with open(fp, "wb") as f:
                    f.write(content)

            out_ofb = os.path.join(td, "test.ofb")
            info = ofb_pack.pack_ofb(src, out_ofb, quality=7, chunk_size=1024)
            self.assertEqual(info["version"], 1)
            self.assertEqual(len(info["files"]), 7)
            # Only Showcase/package_meta.json sits in Bootstrap so pre-GUI startup writes zero PE files.
            boot_files = [fe for fe in info["files"] if fe["group"] == ofb_pack.GROUP_BOOTSTRAP]
            self.assertEqual([fe["path"].lower() for fe in boot_files], ["showcase/package_meta.json"])
            chunk_groups = [c["group"] for c in info["chunks"]]
            self.assertEqual(chunk_groups[0], ofb_pack.GROUP_BOOTSTRAP)
            self.assertEqual(
                set(chunk_groups),
                {ofb_pack.GROUP_BOOTSTRAP, ofb_pack.GROUP_CORE, ofb_pack.GROUP_PHYSX, ofb_pack.GROUP_VCPP},
            )
            core_chunks = [c for c in info["chunks"] if c["group"] == ofb_pack.GROUP_CORE]
            self.assertGreaterEqual(len(core_chunks), 3)
            self.assertTrue(any(c["codec"] == ofb_pack.CODEC_BROTLI for c in info["chunks"]))
            self.assertIn("uninstaller.exe", info["paths_lower"])
            self.assertIn("display.driver/nv_dispi.inf", info["paths_lower"])

            info2 = ofb_pack.inspect_ofb(out_ofb)
            self.assertEqual(info2["files"], info["files"])
            self.assertEqual(len(info2["chunks"]), len(info["chunks"]))

            out_store = os.path.join(td, "store.ofb")
            info_store = ofb_pack.pack_ofb(src, out_store, quality=0, chunk_size=1024, max_workers=1)
            self.assertTrue(all(c["codec"] == ofb_pack.CODEC_STORE for c in info_store["chunks"]))

            with self.assertRaises(ValueError):
                ofb_pack.pack_ofb(src, os.path.join(td, "bad0.ofb"), quality=1, chunk_size=0)
            with self.assertRaises(ValueError):
                ofb_pack.pack_ofb(src, os.path.join(td, "bad_big.ofb"), quality=1, chunk_size=128 * 1024 * 1024)

            # Single-pass prefix_bytes embeds clean stub directly without intermediate payload file
            dl_src = os.path.join(td, "pref_only")
            os.makedirs(os.path.join(dl_src, "MSVCRT"), exist_ok=True)
            with open(os.path.join(dl_src, "MSVCRT", "vc_redist.x64.exe"), "wb") as f:
                f.write(b"AAAA" * 1024)
            stub = b"MZ_STUB_PREFIX_1234"
            out_pref = os.path.join(td, "prefixed.exe")
            info_pref = ofb_pack.pack_ofb(dl_src, out_pref, quality=7, chunk_size=2048, prefix_bytes=stub)
            with open(out_pref, "rb") as f:
                self.assertEqual(f.read(len(stub)), stub)
            self.assertEqual(info_pref["paths_lower"], {"msvcrt/vc_redist.x64.exe"})
            info_pref2 = ofb_pack.inspect_ofb(out_pref, offset=len(stub))
            self.assertEqual(info_pref2["paths_lower"], {"msvcrt/vc_redist.x64.exe"})


if __name__ == "__main__":
    unittest.main()
