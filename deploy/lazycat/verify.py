"""Check all image references and blobs before distributing a local LPK."""
import gzip
import hashlib
import json
import sys
import tarfile

import yaml


def check(ok, message):
    if not ok:
        raise ValueError(message)


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


with tarfile.open(sys.argv[1]) as package:
    def read(name):
        return package.extractfile(name).read()

    def blob(desc):
        data = read("images/blobs/sha256/" + desc["digest"].split(":")[1])
        check(len(data) == desc["size"] and digest(data) == desc["digest"], "bad blob")
        return data

    services = yaml.safe_load(read("manifest.yml"))["services"]
    lock = yaml.safe_load(read("images.lock"))["images"]["runtime"]
    check(set(services) == {"nio-mate"}, "unexpected services")
    check(services["nio-mate"]["image"] == "embed:runtime@" + lock["image_id"], "external image")
    check(not lock.get("upstream"), "external upstream")
    entry, = json.loads(read("images/index.json"))["manifests"]
    check(entry["annotations"]["org.opencontainers.image.ref.name"] == "runtime", "bad alias")
    manifest = json.loads(blob(entry))
    check(manifest["config"]["digest"] == lock["image_id"], "wrong config")
    config = json.loads(blob(manifest["config"]))
    check((config["os"], config["architecture"]) == ("linux", "amd64"), "wrong platform")
    layers = manifest["layers"]
    ids = config["rootfs"]["diff_ids"]
    check(len(ids) == len(layers) == len(lock["layers"]) > 0, "missing layers")
    for desc, item, diff_id in zip(layers, lock["layers"], ids):
        check(item["source"] == "embed" and item["digest"] == desc["digest"], "external layer")
        raw = blob(desc)
        if desc["mediaType"].endswith("+gzip"):
            raw = gzip.decompress(raw)
        check(digest(raw) == diff_id, "bad image layer")
    print("Verified all embedded runtime layers")
