"""Single-source-of-truth README, changelog, and SVG badge synchronization tests."""

import json
import os
import shutil
import sys
import tempfile
import unittest

_TESTS_DIR = os.path.dirname(os.path.abspath(__file__))
if _TESTS_DIR not in sys.path:
    sys.path.insert(0, _TESTS_DIR)

from pipeline_helpers import REPO_ROOT, sync_release_docs  # noqa: E402


class TestSyncReleaseDocs(unittest.TestCase):
    def test_sync_all_generates_docs_and_passes_check(self):
        with tempfile.TemporaryDirectory() as td:
            for d in ("data", "docs", "assets"):
                os.makedirs(os.path.join(td, d), exist_ok=True)
            with open(os.path.join(td, "data", "devices.json"), "w", encoding="utf-8") as f:
                json.dump(
                    {
                        "schema_version": 2,
                        "templates": {},
                        "devices": [
                            {"key": f"K{i}", "template": "t", "hwid": f"PCI\\VEN_10DE&DEV_000{i}", "name": f"NVIDIA GPU {i}"}
                            for i in range(1, 10)
                        ] + [
                            {
                                "key": "K10",
                                "template": "t",
                                "hwid": "PCI\\VEN_10DE&DEV_0010",
                                "name": "NVIDIA GeForce RTX 6090",
                                "series": "RTX 60 (Rubin)",
                            }
                        ],
                    },
                    f,
                )
            with open(os.path.join(td, "data", "games_showcase.json"), "w", encoding="utf-8") as f:
                json.dump([{"id": f"g{i}"} for i in range(17)], f)
            with open(os.path.join(td, "data", "build_profile.json"), "w", encoding="utf-8") as f:
                json.dump({"nvpi": {"version": "3.0.2.1"}}, f)
            shutil.copy2(os.path.join(REPO_ROOT, "README.md"), os.path.join(td, "README.md"))
            shutil.copy2(os.path.join(REPO_ROOT, "README_EN.md"), os.path.join(td, "README_EN.md"))

            changed, ssot = sync_release_docs.sync_all(
                repo_dir=td,
                version="625.10",
                size_bytes=850 * 1024 * 1024,
                check=False,
            )
            self.assertEqual(ssot["version"], "625.10")
            self.assertEqual(ssot["gpu_count"], 10)
            self.assertEqual(ssot["size_mib"], 850)
            self.assertEqual(len(changed), 5)
            self.assertNotIn(os.path.join("data", "build_profile.json"), changed)

            with open(os.path.join(td, "docs", "SUPPORTED_DEVICES.md"), encoding="utf-8") as f:
                sup = f.read()
            self.assertIn("(10 моделей / конфигураций)", sup)
            self.assertIn("| 10 | `PCI\\VEN_10DE&DEV_0010` | **NVIDIA GeForce RTX 6090** |", sup)

            with open(os.path.join(td, "assets", "btn_download_v202_ru.svg"), encoding="utf-8") as f:
                svg_ru = f.read()
            self.assertIn("625.10 v2.0.2", svg_ru)
            self.assertIn("[STABLE • 850 МиБ]", svg_ru)

            with open(os.path.join(td, "README_EN.md"), encoding="utf-8") as f:
                rd_en = f.read()
            self.assertIn("OpenFrankenDriver_v2.0.2_625.10.exe", rd_en)
            self.assertIn("assets/btn_download_v202_en.svg", rd_en)
            self.assertIn("**10 mutant GPU entries**", rd_en)
            self.assertIn("10 configurations", rd_en)
            self.assertIn("**— RTX 60 (Rubin)** | RTX 6090", rd_en)
            self.assertIn("GPU 9", rd_en)
            self.assertIn("~610–640 MiB", rd_en)

            # Marker sync works even when surrounding prose changes
            with open(os.path.join(td, "README_EN.md"), "w", encoding="utf-8") as f:
                f.write(rd_en.replace("NVIDIA WHQL driver package", "Custom WHQL driver package"))
            ch_prose, _ = sync_release_docs.sync_all(repo_dir=td, version="625.10", size_bytes=850 * 1024 * 1024, check=True)
            self.assertNotIn("README_EN.md", ch_prose)

            again, _ = sync_release_docs.sync_all(
                repo_dir=td,
                version="625.10",
                size_bytes=850 * 1024 * 1024,
                check=True,
            )
            self.assertEqual(again, [])

            # Without built EXE on disk, load_ssot keeps README sizes instead of falling back to stale constants
            clean_check, clean_ssot = sync_release_docs.sync_all(repo_dir=td, check=True)
            self.assertEqual(clean_check, [])
            self.assertEqual(clean_ssot["size_mib"], 850)

    def test_load_ssot_ignores_external_release_json_and_updates_v2_download_url(self):
        with tempfile.TemporaryDirectory() as outer:
            repo_dir = os.path.join(outer, "repo")
            for d in ("data", "docs", "assets"):
                os.makedirs(os.path.join(repo_dir, d), exist_ok=True)
            shutil.copy2(os.path.join(REPO_ROOT, "data", "devices.json"), os.path.join(repo_dir, "data", "devices.json"))
            shutil.copy2(os.path.join(REPO_ROOT, "data", "games_showcase.json"), os.path.join(repo_dir, "data", "games_showcase.json"))
            shutil.copy2(os.path.join(REPO_ROOT, "data", "build_profile.json"), os.path.join(repo_dir, "data", "build_profile.json"))
            shutil.copy2(os.path.join(REPO_ROOT, "README.md"), os.path.join(repo_dir, "README.md"))
            shutil.copy2(os.path.join(REPO_ROOT, "README_EN.md"), os.path.join(repo_dir, "README_EN.md"))

            with open(os.path.join(outer, "OpenFrankenDriver_v2_Beta_699.99.exe.release.json"), "w", encoding="utf-8") as f:
                json.dump({"version": "699.99", "size_bytes": 999_000_000}, f)
            ssot = sync_release_docs.load_ssot(repo_dir=repo_dir)
            self.assertNotEqual(ssot["version"], "699.99")

            sync_release_docs.sync_all(
                repo_dir=repo_dir,
                version="625.10",
                size_bytes=820 * 1024 * 1024,
                download_url="https://disk.yandex.ru/d/NEWV2LINK123",
                check=False,
            )
            with open(os.path.join(repo_dir, "README.md"), encoding="utf-8") as f:
                ru_txt = f.read()
            self.assertEqual(ru_txt.count("https://disk.yandex.ru/d/NEWV2LINK123"), 2)
            self.assertIn("Яндекс Диск, ~820 МиБ", ru_txt)
            self.assertIn("[Яндекс Диск (~820 МиБ / 860 МБ)](https://disk.yandex.ru/d/NEWV2LINK123)", ru_txt)
            self.assertIn("https://disk.yandex.ru/d/Tr1OtMxW69En1Q", ru_txt)

            sync_release_docs.sync_all(
                repo_dir=repo_dir,
                version="625.10",
                size_bytes=820 * 1024 * 1024,
                v1_driver_ver="625.14",
                v1_ver="v1.1.2",
                v1_mib=830,
                v1_url="https://disk.yandex.ru/d/NEWV1LINK456",
                check=False,
            )
            with open(os.path.join(repo_dir, "README.md"), encoding="utf-8") as f:
                ru_v1_txt = f.read()
            with open(os.path.join(repo_dir, "assets", "btn_download_v1_ru.svg"), encoding="utf-8") as f:
                v1_svg = f.read()
            self.assertEqual(ru_v1_txt.count("https://disk.yandex.ru/d/NEWV2LINK123"), 2)
            self.assertIn("https://disk.yandex.ru/d/NEWV1LINK456", ru_v1_txt)
            self.assertIn("625.14 WHQL (v1.1.2 Stable)", ru_v1_txt)
            self.assertIn("СКАЧАТЬ 625.14 v1.1.2", v1_svg)
            self.assertIn("[v1 STABLE • 830 МиБ]", v1_svg)

            # DL_LINK marker updates prose link regardless of custom host text
            with open(os.path.join(repo_dir, "README.md"), "w", encoding="utf-8") as f:
                f.write(
                    ru_v1_txt.replace("[Яндекс Диск (", "[GitHub Releases (").replace("[Google Drive (", "[GitHub Releases (")
                )
            sync_release_docs.sync_all(
                repo_dir=repo_dir,
                version="625.10",
                size_bytes=820 * 1024 * 1024,
                download_url="https://github.com/example/release/download/v1",
                check=False,
            )
            with open(os.path.join(repo_dir, "README.md"), encoding="utf-8") as f:
                gh_txt = f.read()
            self.assertEqual(gh_txt.count("https://github.com/example/release/download/v1"), 2)
            self.assertIn("[GitHub Releases (~820 МиБ / 860 МБ)](https://github.com/example/release/download/v1)", gh_txt)

    def test_sync_release_notes_if_present_updates_existing_notes(self):
        with tempfile.TemporaryDirectory() as td:
            exe_p = os.path.join(td, "OpenFrankenDriver_v2_625.10.exe")
            with open(exe_p, "wb") as f:
                f.write(b"MZ")
            payload = {
                "version": "625.10",
                "exe_name": "OpenFrankenDriver_v2_625.10.exe",
                "size_bytes": 850 * 1024 * 1024,
                "sha256": "a" * 64,
                "mutant_gpu_count": 70,
                "component_versions": {"display": "625.10", "physx": "9.26", "hdaudio": "1.4", "vcpp": "14.44", "nvpi": "3.0.2.1"},
            }
            with open(f"{exe_p}.release.json", "w", encoding="utf-8") as f:
                json.dump(payload, f)
            notes_p = f"{exe_p}.release_notes.md"
            with open(notes_p, "w", encoding="utf-8") as f:
                f.write("stale notes without url")
            dl = "https://disk.yandex.ru/d/NEWRELEASE999"
            self.assertEqual(sync_release_docs.sync_release_notes_if_present(exe_p, dl, check=True), notes_p)
            self.assertEqual(open(notes_p, encoding="utf-8").read(), "stale notes without url")
            self.assertEqual(sync_release_docs.sync_release_notes_if_present(exe_p, dl, check=False), notes_p)
            self.assertIn(dl, open(notes_p, encoding="utf-8").read())
            self.assertIsNone(sync_release_docs.sync_release_notes_if_present(exe_p, dl, check=True))

    def test_release_notes_header_uses_versioned_exe_tag(self):
        md = sync_release_docs.render_release_notes_md({
            "version": "621.47",
            "exe_name": "OpenFrankenDriver_v2.0.2_621.47.exe",
            "size_bytes": 918_472_720,
            "sha256": "b" * 64,
            "mutant_gpu_count": 70,
            "component_versions": {"display": "621.47"},
        })
        self.assertTrue(md.startswith("# OpenFrankenDriver 621.47 v2.0.2\n"))


if __name__ == "__main__":
    unittest.main()
