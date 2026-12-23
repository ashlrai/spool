# Sign the Mac app

macOS keeps what you allow an app, such as reading your Desktop, for as long as it knows
the app by its signature. A local signature fits only one build, so macOS asks again
after each update. There are two ways to sign that last:

| | Key of the project | Apple Developer ID |
| --- | --- | --- |
| Costs | Nothing | A paid membership |
| Set up with | One command | [Nine steps](#use-an-apple-developer-id) |
| macOS asks again after an update | No | No |
| macOS stops the first download | Yes, [once](releases.md#open-the-app-for-the-first-time) | No |

If both are there, a release uses the Developer ID. If neither is there, the release is
still made, with a local signature.

## Make the key of the project

The owner of the repository does this once, in their own terminal, with `gh` signed in as
an administrator. No agent may do it. In a checkout of `main`:

```sh
python3 release/signing_key.py
```

It lets only the branch `main` use the environment `signing` on GitHub. Then it makes a
key with a certificate for 20 years, gives both to that environment and shows the
fingerprint. The key is never in a file on your computer, and GitHub shows it to nobody.

The first release after that is a new app to macOS, so it asks once more. The ones after
it have the same name and certificate, and that is what macOS
[goes by](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements).
To look at it yourself:

```sh
codesign -d -r- /Applications/Spool.app
```

`certificate leaf` means that it lasts, `cdhash` that it fits only this build. macOS still
asks you when:

- Spool reads a protected folder for the first time, or one you did not allow before.
- The key was replaced. The command refuses that without `--replace`.
- Releases move from this key to a Developer ID, once.
- You build Spool yourself. Such a build has a local signature.

Nobody can take this certificate back, as Apple can with one of its own. Whoever has the
key can make an app that macOS takes for Spool on a Mac where Spool is allowed something.
If it leaks, replace it and release a new version.

## Use an Apple Developer ID

The app then opens with a double click, because Apple
[notarizes](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)
it. The first time, macOS only asks whether you want to open a download.

You need a paid [Apple Developer Program](https://developer.apple.com/programs/)
membership, a Mac, and `gh` signed in as an administrator of the repository. Only
the Account Holder of the membership can create the certificate. It names the
person or organization that holds the membership, and anyone can read that name
in the app.

Do these steps yourself, in a browser and your own terminal. Never give one of
these files or values to an agent, a chat or an issue, and keep them out of
every repository.

1. Skip this if you have made the key of the project. On GitHub, open
   **Settings → Environments** in the repository. Create the
   environment `signing`, or open it if a release has already made it. Under
   **Deployment branches** choose **Selected branches and tags** and add a rule
   for the branch `main`. Leave the other rules off, or each release waits for
   them.
2. Make a private folder with `mkdir -m 700 ~/spool-signing`. In Keychain Access
   choose **Keychain Access → Certificate Assistant → Request a Certificate from
   a Certificate Authority**. Enter your email address and a name for the key,
   leave the CA address empty, choose **Saved to disk** and pick that folder.
3. As the Account Holder, open
   [Certificates, Identifiers & Profiles](https://developer.apple.com/account/resources).
   Add a certificate and choose **Developer ID Application**. If Apple asks for
   an intermediary, choose **G2 Sub-CA**. Upload the request, then download the
   certificate and double-click it.
4. In Keychain Access, find the certificate under **My Certificates** and open
   the arrow beside it. Select both the certificate and its key, choose **File →
   Export Items** and save `certificate.p12` in the folder. Give it a long new
   password.
5. In [App Store Connect](https://appstoreconnect.apple.com/), open **Users and
   Access → Integrations → App Store Connect API**. The first time, the Account
   Holder has to request access there. Under **Team Keys** generate a key with
   the **Developer** role. An individual key can't notarize. Download the key,
   move it to the folder and keep the page open.
6. Send everything to GitHub. The last command asks for three values: the
   password from step 4, the **Issuer ID** above the keys and the **Key ID**
   beside yours.

   ```sh
   cd ~/spool-signing
   openssl base64 -A -in certificate.p12 |
     gh secret set APPLE_CERTIFICATE --env signing --repo ashlrai/spool
   gh secret set APPLE_API_PRIVATE_KEY --env signing --repo ashlrai/spool < AuthKey_*.p8
   for name in APPLE_CERTIFICATE_PASSWORD APPLE_API_ISSUER APPLE_API_KEY; do
     echo "$name"
     gh secret set "$name" --env signing --repo ashlrai/spool
   done
   ```

7. Delete the folder with `rm -r ~/spool-signing`. The certificate stays in your
   keychain. Apple offers the key only once. If you need it again, make a new
   one and revoke the old one.
8. [Prepare a draft](releases.md#prepare-a-draft) of the next release. The log of
   each Mac build says `Signed with a Developer ID and notarized by Apple.`, and
   the draft says so too. The very first time, Apple can need hours. The build
   then stops after half an hour, so start it again later.
9. Download the Mac app from that draft with a browser, drag it into Applications and open it.
   Publish the draft if macOS only asks whether you want to open a download.
   Later releases need none of these steps.

## What a release does with them

Everything is compiled first. Then one step of the two Mac builds gets the
secrets. It signs the app and the engine inside it. With the key of the project it
stops if macOS would not know the next release by the result. With a Developer ID it
sends the app to Apple and attaches Apple's ticket. The standalone command line is a copy of that engine.
It can't carry a ticket itself, so macOS looks it up online. All later checks
and the provenance cover these final files. The disk image gets a copy of the finished app. The
image itself has no signature: macOS looks at the app inside.

A [trial](releases.md#try-a-change-of-the-build) gets no secret. It signs with a key made for it
alone, so what is wrong with this way shows before a release.

If only some of the five Apple secrets are there, if Apple refuses the app or if this
takes more than half an hour, the build stops and nothing is published. The log
says why, but not that the time ran out. Start the release again after fixing
it.

Apple notarizes only apps that use its
[hardened runtime](https://developer.apple.com/documentation/security/hardened-runtime).
Spool asks for [one entitlement](../desktop/src-tauri/Entitlements.plist) there:
Apple events, to read the usage pages you choose in your browser. macOS still
asks you first. Agents, Python and other tools that Spool starts are programs of
their own. The limits on Spool don't apply to them, so they need no entry here.

## Who can reach the secrets

GitHub gives them only to a run on `main`. Only the two Mac builds
of a release ask for them, and only the signing step names them. A pull request
can't use them, whether it comes from a fork or from a branch of this
repository. The step runs on the computer that has just compiled Spool with its
locked dependencies. Whoever can change `main` or one of those dependencies
could reach the secrets, so review both with that in mind.

## Renew, replace or stop

Apple issues the certificate for one year. Before it ends, repeat steps 2 to 4,
send `APPLE_CERTIFICATE` and `APPLE_CERTIFICATE_PASSWORD` again as in step 6 and
delete the folder. Apps that are already released keep opening.

To stop using it, delete all five secrets. The next release has the key of the project
again, or a local signature if there is none. Spool [does not put it](releases.md#keep-spool-up-to-date) in the place of an
app that Apple has notarized.

If the API key leaks, revoke it in App Store Connect. If the certificate leaks,
[ask Apple to revoke it](https://developer.apple.com/help/account/certificates/certificates-overview).
macOS then refuses every app that was signed with it, even one that is already
installed, so release a new one as soon as you can.

## Windows

The Windows packages have no signature, and Windows can warn before the first
launch. [Azure Artifact Signing](https://learn.microsoft.com/en-us/azure/artifact-signing/overview),
once called Trusted Signing, would need a paid subscription, a verified identity
and a sign-in to Azure from the build job. That is left for a change of its own.
