/// Pure-Dart GitHub Releases update decision policy (zero Flutter/OS imports).
class ReleaseAssetInfo {
  const ReleaseAssetInfo({
    required this.name,
    required this.downloadUrl,
    this.digest,
    this.sizeBytes = 0,
  });

  final String name;
  final String downloadUrl;
  final String? digest;
  final int sizeBytes;
}

class AppUpdatePolicy {
  static final RegExp _semverRe =
      RegExp(r'^v?(\d+)\.(\d+)\.(\d+)(?:[+-].*)?$');
  static final RegExp _sha256Re = RegExp(r'^(?:sha256:)?([0-9a-fA-F]{64})$');

  static List<int>? parseSemver(String raw) {
    final m = _semverRe.firstMatch(raw.trim());
    if (m == null) return null;
    return [
      int.parse(m.group(1)!),
      int.parse(m.group(2)!),
      int.parse(m.group(3)!),
    ];
  }

  static bool isNewerVersion(String current, String candidate) {
    final cur = parseSemver(current);
    final cand = parseSemver(candidate);
    if (cur == null || cand == null) return false;
    for (var i = 0; i < 3; i++) {
      if (cand[i] != cur[i]) return cand[i] > cur[i];
    }
    return false;
  }

  static ReleaseAssetInfo? selectReleaseAsset(
    List<ReleaseAssetInfo> assets, {
    required bool isAndroid,
  }) {
    if (isAndroid) {
      for (final a in assets) {
        final lower = a.name.toLowerCase();
        if (lower.endsWith('-android-release.apk') &&
            !lower.contains('unsigned') &&
            !lower.contains('debug')) {
          return a;
        }
      }
      for (final a in assets) {
        final lower = a.name.toLowerCase();
        if (lower.endsWith('-release.apk') &&
            !lower.contains('unsigned') &&
            !lower.contains('debug')) {
          return a;
        }
      }
      return null;
    }

    // Windows: prefer Flutter bundle zip, fallback to winui zip
    for (final a in assets) {
      final lower = a.name.toLowerCase();
      if (lower.endsWith('-flutter-win-x64.zip')) {
        return a;
      }
    }
    for (final a in assets) {
      final lower = a.name.toLowerCase();
      if (lower.endsWith('-winui-x64.zip')) {
        return a;
      }
    }
    return null;
  }

  static bool isTrustedGitHubUrl(Uri uri) {
    if (uri.scheme.toLowerCase() != 'https') return false;
    final host = uri.host.toLowerCase();
    return host == 'github.com' ||
        host == 'api.github.com' ||
        host == 'objects.githubusercontent.com' ||
        host == 'release-assets.githubusercontent.com' ||
        host.endsWith('.githubusercontent.com');
  }

  static String? normalizeSha256Digest(String? raw) {
    if (raw == null || raw.trim().isEmpty) return null;
    final m = _sha256Re.firstMatch(raw.trim());
    return m?.group(1)?.toLowerCase();
  }
}
