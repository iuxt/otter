"""Sign Otter's two architecture-specific appcasts with the pinned Sparkle tools."""
import base64
import os
from pathlib import Path
import subprocess
import xml.etree.ElementTree as ET

PUBLIC_KEY = Path(__file__).parent / "packaging/macos/sparkle.pub"
NS = "http://www.andymatuschak.org/xml-namespaces/sparkle"
ET.register_namespace("sparkle", NS)


def channel(item, signature):
    rss = ET.Element("rss", version="2.0")
    feed = ET.SubElement(rss, "channel")
    ET.SubElement(feed, "title").text = "Otter"
    ET.SubElement(feed, f"{{{NS}}}bundleIdentifier").text = "com.iuxt.otter"
    update = ET.SubElement(feed, "item")
    ET.SubElement(update, "title").text = "Otter " + item["version"]
    for key in ("version", "shortVersionString", "minimumSystemVersion"):
        ET.SubElement(update, f"{{{NS}}}{key}").text = "13.0" if key == "minimumSystemVersion" else item["version"]
    enclosure = ET.SubElement(update, "enclosure", url=item["url"], length=str(item["size"]), type="application/octet-stream")
    enclosure.set(f"{{{NS}}}edSignature", signature)
    return rss


class Signer:
    def __init__(self, private):
        sdk = os.environ.get("SPARKLE_DIR")
        if not sdk or not private:
            raise ValueError("Signing requires SPARKLE_DIR and SPARKLE_PRIVATE_KEY")
        self.tool = Path(sdk) / "bin/sign_update"
        self.private = private.strip() + "\n"
        public = os.environ.get("SPARKLE_PUBLIC_KEY", PUBLIC_KEY.read_text().strip())
        # Verify key continuity before signing anything. Never pass a secret in argv.
        check = """
import Foundation
import CryptoKit
guard let line = readLine(), let seed = Data(base64Encoded: line),
      let key = try? Curve25519.Signing.PrivateKey(rawRepresentation: seed),
      key.publicKey.rawRepresentation.base64EncodedString() == CommandLine.arguments.last
else { exit(1) }
"""
        if subprocess.run(["swift", "-e", check, public], input=self.private, text=True).returncode:
            raise ValueError("Sparkle key does not match the application public key")

    def run(self, *args):
        proc = subprocess.run([self.tool, "--ed-key-file", "-", *args], input=self.private,
                              text=True, capture_output=True)
        if proc.returncode:
            raise ValueError(f"Sparkle {args[0]} failed on {Path(args[1]).name}")
        return proc.stdout.strip()

    def feeds(self, items, output, verify_only=False):
        for platform in ("macos-arm64", "macos-x86_64"):
            item = items[platform]
            package = output / item["path"].name
            path = output / f"appcast-{platform}.xml"
            if not verify_only:
                signature = self.run("-p", package)
                ET.ElementTree(channel(item, signature)).write(path, encoding="utf-8", xml_declaration=True)
                self.run("-p", path)
            self.run("--verify", path)
            rss = ET.parse(path).getroot()
            signature = ""
            enclosure = rss.find("channel/item/enclosure")
            if enclosure is not None:
                signature = enclosure.get(f"{{{NS}}}edSignature", "")
            if len(base64.b64decode(signature, validate=True)) != 64 or ET.tostring(rss) != ET.tostring(channel(item, signature)):
                raise ValueError(f"Invalid signed feed for {platform}")
            self.run("--verify", package, signature)
