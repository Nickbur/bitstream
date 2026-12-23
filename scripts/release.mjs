// Builds what a Bitstream release publishes next to its packages, from the packages themselves:
// latest.json for the in-app updater, SHA256SUMS.txt, and the manifests for Scoop, winget and Homebrew.
// The release workflow runs it once every package is built, signed and in one folder:
//
//     node scripts/release.mjs <folder> <version>
//
// Logic lives here rather than in the workflow so it has tests and runs the same on any machine.

import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

export const REPOSITORY = 'Nickbur/bitstream';
const HOMEPAGE = 'https://burakov.net/projects/bitstream/';
const DESCRIPTION = 'Audio player with a spectrum visualizer, a 10-band equalizer and a playlist in one window.';

/** The files every release carries, by what they are. */
export const ASSETS = {
    windowsSetup: 'Bitstream-win-x64.exe',
    windowsPortable: 'Bitstream-win-x64-portable.zip',
    macArmDmg: 'Bitstream-mac-arm64.dmg',
    macIntelDmg: 'Bitstream-mac-x64.dmg',
    macArmApp: 'Bitstream-mac-arm64.app.tar.gz',
    macIntelApp: 'Bitstream-mac-x64.app.tar.gz',
};

/** The updater downloads these; each has a `.sig` from `cargo packager signer sign` next to it. */
const UPDATER_PLATFORMS = [
    { key: 'windows-x86_64', file: ASSETS.windowsSetup, format: 'nsis' },
    { key: 'macos-aarch64', file: ASSETS.macArmApp, format: 'app' },
    { key: 'macos-x86_64', file: ASSETS.macIntelApp, format: 'app' },
];

export function downloadUrl(version, file) {
    return `https://github.com/${REPOSITORY}/releases/download/v${version}/${file}`;
}

export function releasePage(version) {
    return `https://github.com/${REPOSITORY}/releases/tag/v${version}`;
}

export function sha256(bytes) {
    return createHash('sha256').update(bytes).digest('hex');
}

/** The static manifest cargo-packager-updater reads: one entry per `<os>-<arch>`. */
export function updateManifest({ version, date, signatures }) {
    const platforms = {};
    for (const { key, file, format } of UPDATER_PLATFORMS) {
        platforms[key] = { url: downloadUrl(version, file), signature: signatures[file], format };
    }
    return { version, pub_date: date, platforms };
}

/** `sha256sum`'s format, so `sha256sum -c SHA256SUMS.txt` checks a download. */
export function checksums(hashes) {
    return Object.keys(hashes)
        .sort()
        .map((file) => `${hashes[file]}  ${file}\n`)
        .join('');
}

/**
 * A Scoop manifest for the portable ZIP. `bitstream-do` goes on the PATH. Before an uninstall or an update (Scoop
 * uninstalls the old version first) the player quits, an AI chat's `bitstream-do mcp` ends, since files in use can't
 * be removed, and the guide for AI agents goes; the next start of a new version writes the guide again.
 */
export function scoopManifest({ version, hash }) {
    const manifest = {
        version,
        description: DESCRIPTION,
        homepage: HOMEPAGE,
        license: 'MIT|Apache-2.0',
        architecture: {
            '64bit': { url: downloadUrl(version, ASSETS.windowsPortable), hash },
        },
        bin: ['bitstream-do.exe'],
        shortcuts: [['bitstream.exe', 'Bitstream']],
        pre_uninstall: [
            'Start-Process -Wait -FilePath "$dir\\bitstream.exe" -ArgumentList \'--quit\'',
            'Get-Process bitstream-do -ErrorAction SilentlyContinue | Stop-Process -Force',
            'Start-Process -Wait -FilePath "$dir\\bitstream.exe" -ArgumentList \'--remove-skill\'',
        ],
        checkver: 'github',
        autoupdate: {
            architecture: {
                '64bit': { url: downloadUrl('$version', ASSETS.windowsPortable) },
            },
        },
    };
    return `${JSON.stringify(manifest, null, 4)}\n`;
}

/**
 * A Homebrew cask for the two disk images. The app updates itself, so brew leaves its upgrades to it. `bitstream-do`
 * goes on the PATH; an uninstall takes the guide for AI agents away before the app goes (macOS has no uninstaller).
 */
export function homebrewCask({ version, armHash, intelHash }) {
    return `cask "bitstream" do
  arch arm: "arm64", intel: "x64"

  version "${version}"
  sha256 arm:   "${armHash}",
         intel: "${intelHash}"

  url "https://github.com/${REPOSITORY}/releases/download/v#{version}/Bitstream-mac-#{arch}.dmg"
  name "Bitstream"
  desc "Audio player with a spectrum visualizer and a 10-band equalizer"
  homepage "${HOMEPAGE}"

  auto_updates true

  app "Bitstream.app"
  binary "#{appdir}/Bitstream.app/Contents/MacOS/bitstream-do"

  uninstall quit:   "net.burakov.Bitstream",
            script: {
              executable:   "#{appdir}/Bitstream.app/Contents/MacOS/bitstream",
              args:         ["--remove-skill"],
              must_succeed: false,
            }

  zap trash: [
    "~/Library/Application Support/net.burakov.Bitstream",
    "~/Library/LaunchAgents/Bitstream.plist",
  ]
end
`;
}

const WINGET_ID = 'burakov.Bitstream';
const WINGET_SCHEMA = '1.10.0';

/** The three winget manifests of a version, by file name. */
export function wingetManifests({ version, hash, date }) {
    const header = (type) =>
        `# yaml-language-server: $schema=https://aka.ms/winget-manifest.${type}.${WINGET_SCHEMA}.schema.json\n\n`;
    const versionFile = `${header('version')}PackageIdentifier: ${WINGET_ID}
PackageVersion: ${version}
DefaultLocale: en-US
ManifestType: version
ManifestVersion: ${WINGET_SCHEMA}
`;
    const installerFile = `${header('installer')}PackageIdentifier: ${WINGET_ID}
PackageVersion: ${version}
InstallerType: nullsoft
Scope: user
InstallModes:
  - interactive
  - silent
  - silentWithProgress
UpgradeBehavior: install
ReleaseDate: ${date}
Installers:
  - Architecture: x64
    InstallerUrl: ${downloadUrl(version, ASSETS.windowsSetup)}
    InstallerSha256: ${hash.toUpperCase()}
ManifestType: installer
ManifestVersion: ${WINGET_SCHEMA}
`;
    const localeFile = `${header('defaultLocale')}PackageIdentifier: ${WINGET_ID}
PackageVersion: ${version}
PackageLocale: en-US
Publisher: burakov
PublisherUrl: https://burakov.net
PackageName: Bitstream
PackageUrl: ${HOMEPAGE}
License: MIT OR Apache-2.0
LicenseUrl: https://github.com/${REPOSITORY}/blob/main/LICENSE-MIT
ShortDescription: ${DESCRIPTION}
Moniker: bitstream
Tags:
  - audio
  - music
  - player
  - equalizer
  - visualizer
ReleaseNotesUrl: ${releasePage(version)}
ManifestType: defaultLocale
ManifestVersion: ${WINGET_SCHEMA}
`;
    return {
        [`${WINGET_ID}.yaml`]: versionFile,
        [`${WINGET_ID}.installer.yaml`]: installerFile,
        [`${WINGET_ID}.locale.en-US.yaml`]: localeFile,
    };
}

/** Reads the packages in `folder` and writes everything the release adds next to them. Returns the exit code. */
export function run(argv, { write = (text) => process.stdout.write(text), now = () => new Date() } = {}) {
    const [folder, version] = argv;
    if (!folder || !/^\d+\.\d+\.\d+$/.test(version ?? '')) {
        write('FAIL release: usage: node scripts/release.mjs <folder> <version, like 1.2.0>\n');
        return 1;
    }
    const needed = [...Object.values(ASSETS), ...UPDATER_PLATFORMS.map(({ file }) => `${file}.sig`)];
    const missing = needed.filter((file) => !existsSync(join(folder, file)));
    if (missing.length > 0) {
        write(`FAIL release: missing in ${folder}: ${missing.join(', ')}\n`);
        return 1;
    }

    const hashes = {};
    for (const file of Object.values(ASSETS)) hashes[file] = sha256(readFileSync(join(folder, file)));
    const signatures = {};
    for (const { file } of UPDATER_PLATFORMS) {
        signatures[file] = readFileSync(join(folder, `${file}.sig`), 'utf8').trim();
    }
    const date = now().toISOString();

    writeFileSync(
        join(folder, 'latest.json'),
        `${JSON.stringify(updateManifest({ version, date, signatures }), null, 4)}\n`,
    );
    writeFileSync(join(folder, 'SHA256SUMS.txt'), checksums(hashes));

    const out = join(folder, 'packaging');
    for (const dir of ['scoop', 'homebrew', 'winget']) mkdirSync(join(out, dir), { recursive: true });
    writeFileSync(
        join(out, 'scoop', 'bitstream.json'),
        scoopManifest({ version, hash: hashes[ASSETS.windowsPortable] }),
    );
    writeFileSync(
        join(out, 'homebrew', 'bitstream.rb'),
        homebrewCask({ version, armHash: hashes[ASSETS.macArmDmg], intelHash: hashes[ASSETS.macIntelDmg] }),
    );
    const winget = wingetManifests({ version, hash: hashes[ASSETS.windowsSetup], date: date.slice(0, 10) });
    for (const [name, text] of Object.entries(winget)) writeFileSync(join(out, 'winget', name), text);

    write(`ok release: ${version}, ${Object.keys(hashes).length} packages, manifests in ${out}\n`);
    return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
    process.exitCode = run(process.argv.slice(2));
}
