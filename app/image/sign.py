"""Signs what pack.sh says about an image (LNX-41). Usage: sign.py <image.txt> <image.json>

The key is in LINUX_IMAGE_KEY, as `ssh-keygen -t ed25519` writes it.
"""

import base64
import json
import os
import sys

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import load_ssh_private_key

key = os.environ["LINUX_IMAGE_KEY"].strip() + "\n"
key = load_ssh_private_key(key.encode(), password=None)
if not isinstance(key, Ed25519PrivateKey):
    sys.exit("error: LINUX_IMAGE_KEY is not an Ed25519 key.")
with open(sys.argv[1], encoding="utf-8") as file:
    image = file.read()
signature = base64.b64encode(key.sign(image.encode())).decode()
with open(sys.argv[2], "w", encoding="utf-8") as file:
    json.dump({"image": image, "signature": signature}, file)
