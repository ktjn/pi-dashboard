"""Static checks of the Pi telemetry collector's config and unit.

The collector itself is an upstream binary; these guard the properties this
repository promises about how it is set up: loopback-only receivers, no
secrets in shipped files, a resource cap, and a dashboard default endpoint
that matches the collector's receiver.
"""

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONFIG = (ROOT / "deploy/telemetry/otelcol.yaml").read_text()
UNIT = (ROOT / "deploy/systemd/pi-dashboard-otelcol.service").read_text()
TELEMETRY_RS = (ROOT / "dashboard-pi/src/telemetry.rs").read_text()
INSTALL = (ROOT / "deploy/install.sh").read_text()
RELEASE = (ROOT / ".github/workflows/release.yml").read_text()


def unit_values(key: str) -> list[str]:
    return re.findall(rf"^{key}=(.*)$", UNIT, flags=re.MULTILINE)


class CollectorConfigTest(unittest.TestCase):
    def test_receivers_listen_on_loopback_only(self) -> None:
        endpoints = re.findall(r"^\s+endpoint:\s*(\S+)", CONFIG, flags=re.MULTILINE)
        receiver_endpoints = [e for e in endpoints if not e.startswith("${env:")]
        self.assertEqual(receiver_endpoints, ["127.0.0.1:14318"])

    def test_dashboard_default_matches_the_collector_receiver(self) -> None:
        self.assertIn('DEFAULT_OTLP_ENDPOINT: &str = "http://127.0.0.1:14318"', TELEMETRY_RS)

    def test_backend_endpoint_and_key_come_from_the_environment(self) -> None:
        self.assertIn("endpoint: ${env:OBSERVABLE_OTLP_ENDPOINT}", CONFIG)
        self.assertIn("Authorization: Bearer ${env:OBSERVABLE_API_KEY}", CONFIG)
        self.assertNotRegex(CONFIG, r"Bearer [^$\s]")

    def test_queue_is_memory_only_and_drops_when_full(self) -> None:
        self.assertNotIn("storage:", CONFIG)
        self.assertNotIn("file_storage", CONFIG)
        self.assertIn("block_on_overflow: false", CONFIG)
        self.assertIn("memory_limiter", CONFIG)

    def test_journal_covers_every_dashboard_unit(self) -> None:
        units = sorted(p.name for p in (ROOT / "deploy/systemd").glob("*.service"))
        for unit in units:
            self.assertIn(f"_SYSTEMD_USER_UNIT: {unit}", CONFIG)

    def test_workarounds_for_observable_metric_merge_and_log_ttl(self) -> None:
        self.assertIn("transform/device_id:", CONFIG)
        self.assertIn('set(datapoint.attributes["home.device.id"], "pi-01")', CONFIG)
        self.assertIn(
            "processors: [memory_limiter, resource_detection/system, resource/device, resource/host_agent, transform/device_id]",
            CONFIG,
        )
        self.assertIn(
            "processors: [memory_limiter, resource_detection/system, resource/device, transform/device_id]",
            CONFIG,
        )
        self.assertIn("transform/log_timestamp:", CONFIG)
        self.assertIn("observed_time_unix_nano", CONFIG)
        self.assertIn("set(log.time, Now())", CONFIG)
        self.assertIn(
            "processors: [memory_limiter, transform/log_timestamp, resource_detection/system, resource/device]",
            CONFIG,
        )


class CollectorUnitTest(unittest.TestCase):
    def test_reads_only_the_telemetry_env_file(self) -> None:
        self.assertEqual(
            unit_values("EnvironmentFile"), ["%h/.config/pi-dashboard/telemetry.env"]
        )

    def test_stays_stopped_without_telemetry_config(self) -> None:
        self.assertIn(
            "%h/.config/pi-dashboard/telemetry.env", unit_values("ConditionPathExists")
        )

    def test_is_capped_below_the_dashboard(self) -> None:
        self.assertEqual(unit_values("MemoryMax"), ["150M"])
        self.assertEqual(unit_values("IOSchedulingClass"), ["idle"])
        self.assertGreater(int(unit_values("Nice")[0]), 0)

    def test_config_follows_the_active_release(self) -> None:
        self.assertIn("--config %h/pi-dashboard/current/telemetry/otelcol.yaml", UNIT)
        self.assertIn("cp -r deploy/telemetry bundle/telemetry", RELEASE)

    def test_journal_dir_checks_for_journal_files(self) -> None:
        exec_start = unit_values("ExecStart")[0]
        self.assertIn("d=/run/log/journal", exec_start)
        self.assertIn("find /var/log/journal", exec_start)
        self.assertIn("*.journal", exec_start)
        self.assertNotIn("[ -d /var/log/journal ]", exec_start)


class InstallTest(unittest.TestCase):
    def test_collector_is_pinned_and_verified_outside_releases(self) -> None:
        self.assertRegex(INSTALL, r'OTELCOL_SHA256="[0-9a-f]{64}"')
        self.assertIn('readonly OTELCOL_DIR="${ROOT}/otelcol"', INSTALL)
        self.assertIn('[ "$actual" = "$OTELCOL_SHA256" ]', INSTALL)

    def test_install_never_creates_the_live_telemetry_env(self) -> None:
        self.assertNotRegex(INSTALL, r'cat > "\$CONFIG_DIR/telemetry\.env"')


if __name__ == "__main__":
    unittest.main()
