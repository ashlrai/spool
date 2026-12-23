"""Make the key that signs Spool's Mac app, and give it to GitHub. The owner runs this once.

Each release then has the same certificate, so macOS takes an update for the app it knows and
keeps what a person allowed. The key passes through pipes alone and is never in a file here.
docs/signing.md says the rest.
"""
import argparse
import hashlib
import json
import re
import ssl
import subprocess
import sys

REPO = "ashlrai/spool"
ENVIRONMENT = "signing"
SECRET = "SPOOL_SIGNING_KEY"
# Nobody can renew it: a new certificate is a new app to macOS. So it is valid for 20 years.
DAYS = 7300
CERTIFICATE = """[req]
distinguished_name = name
x509_extensions = use
prompt = no
[name]
CN = Spool
[use]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
"""


class Stopped(Exception):
    pass


def run(*argv, text=None):
    try:
        done = subprocess.run(argv, input=text, stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf-8")
    except OSError as error:
        raise Stopped(f"{argv[0]} could not start: {error.strerror}.") from error
    if done.returncode:
        raise Stopped(f"{argv[0]} {argv[1]} did not work: {done.stderr.strip()}")
    return done.stdout


def make():
    """A new key and its certificate, as one text."""
    return run("/usr/bin/openssl", "req", "-x509", "-new", "-newkey", "rsa:3072", "-nodes", "-sha256",
               "-days", str(DAYS), "-config", "/dev/stdin", "-keyout", "/dev/stdout", "-out", "/dev/stdout",
               text=CERTIFICATE)


def fingerprint(pem):
    """What macOS knows the certificate by."""
    (certificate,) = re.findall(r"-----BEGIN CERTIFICATE-----.+?-----END CERTIFICATE-----", pem, re.S)
    return hashlib.sha1(ssl.PEM_cert_to_DER_cert(certificate)).hexdigest()


def api(route, method="GET", body=None):
    given = [] if body is None else ["--input", "-"]
    said = run("gh", "api", "--method", method, f"repos/{REPO}/{route}", *given, text=body and json.dumps(body))
    return json.loads(said)


def only_main():
    """Close the environment to every branch but main, before there is a key in it."""
    by_hand = (f"Open Settings, Environments, {ENVIRONMENT} on GitHub, let only the branch main use it, "
               "and run this again.")
    found = [each for each in api("environments?per_page=100")["environments"] if each["name"] == ENVIRONMENT]
    policy = found and found[0]["deployment_branch_policy"]
    if not policy:
        # GitHub replaces all rules at once, and one that somebody has set must not get lost here.
        if found and found[0]["protection_rules"]:
            raise Stopped(by_hand)
        api(f"environments/{ENVIRONMENT}", "PUT",
            {"deployment_branch_policy": {"protected_branches": False, "custom_branch_policies": True}})
    elif not policy["custom_branch_policies"]:
        raise Stopped(by_hand)
    route = f"environments/{ENVIRONMENT}/deployment-branch-policies"
    open_to = [(each["name"], each.get("type", "branch")) for each in api(route)["branch_policies"]]
    if not open_to:
        api(route, "POST", {"name": "main", "type": "branch"})
    elif open_to != [("main", "branch")]:
        raise Stopped(by_hand)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--replace", action="store_true",
                        help="make a new key although there is one. macOS then asks everybody once more")
    args = parser.parse_args()
    if not sys.stdin.isatty():
        raise Stopped("Run this yourself in a terminal. No agent and no script may make this key.")
    only_main()
    kept = json.loads(run("gh", "secret", "list", "--env", ENVIRONMENT, "--repo", REPO, "--json", "name"))
    if SECRET in [each["name"] for each in kept] and not args.replace:
        raise Stopped("There is a key already. With another one macOS would ask everybody once more what Spool may "
                      "read. If you want that, add --replace.")
    pem = make()
    run("gh", "secret", "set", SECRET, "--env", ENVIRONMENT, "--repo", REPO, text=pem)
    print(f"GitHub has the key, and nobody else. Its certificate has the fingerprint {fingerprint(pem)}.\n"
          "The next release is signed with it. Do nothing else.")


if __name__ == "__main__":
    try:
        main()
    except Stopped as error:
        sys.exit(f"Stopped. {error}")
