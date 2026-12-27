# Microsoft Store packaging

GitHub Releases and Microsoft Store submissions are separate. A release includes
the portable x64 and ARM64 executables, the two ZIPs and `SHA256SUMS.txt`.
The **CI (all checks)** job also builds a disposable MSIX bundle with a test
identity. That bundle is never uploaded or submitted.

## First submission

1. Sign in to [Partner Center](https://partner.microsoft.com/dashboard),
   complete developer verification and reserve the app name as an **MSIX**
   product. Each app needs its own reservation, not another app's identity.
2. In this repository, open **Settings > Secrets and variables > Actions >
   Variables**. Copy the following values exactly from **Product identity**
   and the app name reservation. These are repository variables, not secrets.

   | Variable | Value |
   | --- | --- |
   | `STORE_PACKAGE_NAME` | Package/Identity/Name, not the family name or product ID |
   | `STORE_PUBLISHER` | Package/Identity/Publisher, including `CN=` |
   | `STORE_PUBLISHER_DISPLAY_NAME` | Package/Properties/PublisherDisplayName |
   | `STORE_DISPLAY_NAME` | Reserved app display name |

3. Open **Actions > Microsoft Store > Run workflow** on `main`. Enter the
   published release tag, for example `v1.0.0`. Leave **Submit an update**
   unchecked. The workflow checks both ZIP hashes, executable architectures
   and versions, then builds one bundle. `v1.0.0` becomes MSIX `1.0.0.0`;
   the fourth component is reserved for the Store.
4. Download the **store-bundle** artifact and extract the `.msixbundle`.
   Review the package on test devices and run the Windows App Certification
   Kit. For local installation use a separately signed test copy. Upload the
   original bundle to Partner Center, not the ZIP or the test-signed copy.
   Microsoft signs the Store distribution.
5. Complete the listing, including real screenshots, a publicly accessible
   privacy policy URL, age ratings, availability and pricing. Explain why
   the native desktop application needs `runFullTrust` and describe the
   Windows APIs it uses. Review and submit the first listing in Partner Center.

See the [MSIX readiness checklist](https://learn.microsoft.com/windows/apps/publish/store-readiness-checklist).
The private repository README is not a public privacy policy URL.

## Later updates

For a **live, free** product, configure the [Store submission API and Partner Center permissions](https://learn.microsoft.com/windows/apps/publish/msstore-dev-cli/github-actions).
Set `STORE_PRODUCT_ID` to this app's Store product ID in repository variables.
Create the `store-production` GitHub environment, restrict it to `main` and
add the following environment secrets:

- `AZURE_AD_TENANT_ID`
- `AZURE_AD_APPLICATION_CLIENT_ID`
- `AZURE_AD_APPLICATION_SECRET`
- `SELLER_ID`

To send just one update, run **Microsoft Store** with the latest stable tag
and **Submit an update** checked. To submit future releases automatically,
set the repository variable `STORE_AUTO_PUBLISH` to `true`. Leave it unset
to keep updates manual. Submission starts certification; it does not mean
the update is already available in the Store.

## Versioning

The first version comes from `Cargo.toml`. Subsequent releases use the most
recent stable version tag on the branch. A breaking commit (`feat!:` or a
`BREAKING CHANGE:` footer) increments the major version, `feat:` increments
the minor version and other changes increment the patch. A higher Cargo
version can set the next release explicitly. Rerunning a published commit
does not replace its assets.
