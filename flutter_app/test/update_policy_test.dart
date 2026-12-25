import 'package:flutter_test/flutter_test.dart';
import 'package:remote_window_app/services/update_policy.dart';

void main() {
  test('semver parsing and comparison', () {
    expect(AppUpdatePolicy.isNewerVersion('0.1.0', 'v0.2.0'), isTrue);
    expect(AppUpdatePolicy.isNewerVersion('0.1.9', '0.2.0'), isTrue);
    expect(AppUpdatePolicy.isNewerVersion('0.2.0', 'v0.2.0'), isFalse);
    expect(AppUpdatePolicy.isNewerVersion('0.3.0', '0.2.9'), isFalse);
    expect(AppUpdatePolicy.isNewerVersion('0.1.0', 'invalid-tag'), isFalse);
  });

  test('asset selection prefers signed release APK and flutter win zip', () {
    const assets = [
      ReleaseAssetInfo(name: 'remote_window-v0.2.0-android-debug.apk', downloadUrl: 'https://github.com/a'),
      ReleaseAssetInfo(name: 'remote_window-v0.2.0-android-release-unsigned.apk', downloadUrl: 'https://github.com/b'),
      ReleaseAssetInfo(name: 'remote_window-v0.2.0-android-release.apk', downloadUrl: 'https://github.com/c'),
      ReleaseAssetInfo(name: 'remote_window-v0.2.0-flutter-win-x64.zip', downloadUrl: 'https://github.com/d'),
      ReleaseAssetInfo(name: 'remote_window-v0.2.0-winui-x64.zip', downloadUrl: 'https://github.com/e'),
    ];
    expect(AppUpdatePolicy.selectReleaseAsset(assets, isAndroid: true)?.name,
        'remote_window-v0.2.0-android-release.apk');
    expect(AppUpdatePolicy.selectReleaseAsset(assets, isAndroid: false)?.name,
        'remote_window-v0.2.0-flutter-win-x64.zip');
  });

  test('trusted GitHub HTTPS host validation', () {
    expect(AppUpdatePolicy.isTrustedGitHubUrl(Uri.parse('https://github.com/gansxx/remote_window/releases')), isTrue);
    expect(AppUpdatePolicy.isTrustedGitHubUrl(Uri.parse('https://objects.githubusercontent.com/foo')), isTrue);
    expect(AppUpdatePolicy.isTrustedGitHubUrl(Uri.parse('https://release-assets.githubusercontent.com/bar')), isTrue);
    expect(AppUpdatePolicy.isTrustedGitHubUrl(Uri.parse('http://github.com/gansxx/remote_window')), isFalse);
    expect(AppUpdatePolicy.isTrustedGitHubUrl(Uri.parse('https://evil.example.com/github.com/a.apk')), isFalse);
  });

  test('SHA-256 digest normalization', () {
    final validHex = 'a' * 64;
    expect(AppUpdatePolicy.normalizeSha256Digest('sha256:${validHex.toUpperCase()}'), validHex);
    expect(AppUpdatePolicy.normalizeSha256Digest(validHex), validHex);
    expect(AppUpdatePolicy.normalizeSha256Digest('md5:1234'), isNull);
    expect(AppUpdatePolicy.normalizeSha256Digest('sha256:short'), isNull);
  });
}
