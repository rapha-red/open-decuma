"""Synthetic checks for scripts/leakguard.py. Every sensitive-looking value is assembled at runtime."""
import importlib.util
from pathlib import Path

spec = importlib.util.spec_from_file_location("leakguard", Path(__file__).resolve().parent.parent / "scripts/leakguard.py")
lg = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lg)


def hits(text, deny=()):
    return lg.check_text("x", text, [lg.deny_pattern(t) for t in deny])


def test_identifiers_are_caught():
    assert hits("IBAN " + "DE00" + " 1234" * 4 + " 56")
    assert hits("Steuernummer " + "/".join(["123", "4567", "8901"]))
    assert hits("USt-IdNr. " + "DE" + "123456789")
    assert hits("Steuer-ID " + " ".join(["12", "345", "678", "901"]))
    assert hits("mail " + "jane.doe" + "@" + "corp-mail.de")


def test_secrets_and_files_are_caught():
    assert hits("k = '" + "sk_" + "live_" + "x" * 24 + "'")
    assert hits("-----BEGIN " + "PRIVATE KEY-----")
    assert lg.check_path("certs/user.pfx") and lg.check_path(".env") and lg.check_path("export/bank.csv")
    assert not lg.check_path("tests/fixtures/bank.csv")


def test_denylist_and_allow_marker():
    assert hits("Kunde ACME Holding zahlt", deny=["acme holding"])
    assert not hits("portal behaviour", deny=["AVIO"])
    assert not hits("Beispiel " + "DE" + "123456789 leakguard: allow")


def test_lockfile_checksums_pass_but_not_elsewhere():
    digits = "".join(["12", "345", "678", "901"])
    assert not hits('checksum = "' + ("ab" + digits).ljust(64, "0") + '"')
    assert hits('note = "' + digits + '"')


def test_ordinary_text_passes():
    assert not hits("Kz 81: 1.600 EUR, Steuer 304,00 EUR, § 13b Abs. 2 UStG, BMF-Schreiben vom 29.12.2025")
    assert not hits("Kontakt: info@example.com")
    assert not hits("Co-Authored-By: Bot <noreply@" + "vendor.com>")
    assert not hits("Decuma <1+someone@users.noreply.github.com>")
