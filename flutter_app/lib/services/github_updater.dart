import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter/services.dart';
import 'package:http/http.dart' as http;
import 'package:package_info_plus/package_info_plus.dart';
import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:url_launcher/url_launcher.dart';

import 'update_policy.dart';

const String kGitHubRepo = 'gansxx/remote_window';
const String kReleasesPageUrl = 'https://github.com/$kGitHubRepo/releases/latest';
const String _kLastCheckMsKey = 'updater_last_check_ms';
const int _kCooldownMs = 24 * 60 * 60 * 1000;

class UpdateCheckResult {
  const UpdateCheckResult({
    required this.currentVersion,
    this.latestVersion,
    this.releaseNotes,
    this.asset,
    this.hasUpdate = false,
    this.error,
  });

  final String currentVersion;
  final String? latestVersion;
  final String? releaseNotes;
  final ReleaseAssetInfo? asset;
  final bool hasUpdate;
  final String? error;
}

class GitHubUpdater {
  static const _channel = MethodChannel('com.gansxx.remotewindow/native');

  Future<String> currentVersion() async {
    try {
      final info = await PackageInfo.fromPlatform();
      if (info.version.isNotEmpty) return info.version;
    } catch (_) {}
    return '0.1.0';
  }

  Future<UpdateCheckResult> checkForUpdates({bool ignoreCooldown = false}) async {
    final curVer = await currentVersion();
    final prefs = await SharedPreferences.getInstance();
    final now = DateTime.now().millisecondsSinceEpoch;
    if (!ignoreCooldown) {
      final last = prefs.getInt(_kLastCheckMsKey) ?? 0;
      if (now - last < _kCooldownMs) {
        return UpdateCheckResult(currentVersion: curVer);
      }
    }
    await prefs.setInt(_kLastCheckMsKey, now);

    final uri = Uri.parse('https://api.github.com/repos/$kGitHubRepo/releases/latest');
    try {
      final resp = await http.get(
        uri,
        headers: const {
          'Accept': 'application/vnd.github+json',
          'User-Agent': 'RemoteWindow-Flutter-Updater',
        },
      ).timeout(const Duration(seconds: 12));

      if (resp.statusCode == 403 || resp.statusCode == 429) {
        return UpdateCheckResult(
          currentVersion: curVer,
          error: 'GitHub API 请求受限 (HTTP ${resp.statusCode})，请在浏览器打开 Releases 页面查看。',
        );
      }
      if (resp.statusCode != 200) {
        return UpdateCheckResult(
          currentVersion: curVer,
          error: '检查更新失败 (HTTP ${resp.statusCode})',
        );
      }

      final jsonMap = jsonDecode(resp.body) as Map<String, dynamic>;
      final tag = (jsonMap['tag_name'] ?? '').toString();
      final body = (jsonMap['body'] ?? '').toString();
      final assetsRaw = (jsonMap['assets'] as List<dynamic>? ?? [])
          .whereType<Map<String, dynamic>>()
          .map(
            (a) => ReleaseAssetInfo(
              name: (a['name'] ?? '').toString(),
              downloadUrl: (a['browser_download_url'] ?? '').toString(),
              digest: a['digest']?.toString(),
              sizeBytes: (a['size'] as num?)?.toInt() ?? 0,
            ),
          )
          .toList();

      final newer = AppUpdatePolicy.isNewerVersion(curVer, tag);
      final asset = newer
          ? AppUpdatePolicy.selectReleaseAsset(assetsRaw, isAndroid: Platform.isAndroid)
          : null;

      return UpdateCheckResult(
        currentVersion: curVer,
        latestVersion: tag,
        releaseNotes: body,
        asset: asset,
        hasUpdate: newer && asset != null,
      );
    } catch (e) {
      return UpdateCheckResult(
        currentVersion: curVer,
        error: '检查更新失败：$e',
      );
    }
  }

  Future<File> downloadAndVerify(
    ReleaseAssetInfo asset, {
    void Function(double progress)? onProgress,
  }) async {
    Uri current = Uri.parse(asset.downloadUrl);
    if (!AppUpdatePolicy.isTrustedGitHubUrl(current)) {
      throw StateError('不受信任的更新下载地址：${current.host}');
    }

    final client = http.Client();
    try {
      http.StreamedResponse? streamed;
      for (var hop = 0; hop < 6; hop++) {
        final req = http.Request('GET', current)..followRedirects = false;
        req.headers['User-Agent'] = 'RemoteWindow-Flutter-Updater';
        final resp = await client.send(req).timeout(const Duration(seconds: 30));
        if (resp.isRedirect ||
            resp.statusCode == 301 ||
            resp.statusCode == 302 ||
            resp.statusCode == 303 ||
            resp.statusCode == 307 ||
            resp.statusCode == 308) {
          final loc = resp.headers['location'];
          if (loc == null || loc.isEmpty) {
            throw StateError('更新重定向缺少 Location');
          }
          final next = current.resolve(loc);
          if (!AppUpdatePolicy.isTrustedGitHubUrl(next)) {
            throw StateError('重定向目标域名不受信任：${next.host}');
          }
          await resp.stream.drain<void>();
          current = next;
          continue;
        }
        streamed = resp;
        break;
      }

      if (streamed == null || streamed.statusCode != 200) {
        throw StateError('下载失败 (HTTP ${streamed?.statusCode ?? 0})');
      }

      final Directory updatesDir;
      if (Platform.isAndroid) {
        final p = await _channel.invokeMethod<String>('getUpdatesDir');
        updatesDir = Directory(p ?? (await getTemporaryDirectory()).path);
      } else {
        final localApp = Platform.environment['LOCALAPPDATA'] ??
            (await getTemporaryDirectory()).path;
        updatesDir = Directory('$localApp\\RemoteWindow\\updates');
      }
      if (!await updatesDir.exists()) {
        await updatesDir.create(recursive: true);
      }
      // Clean stale update files
      for (final ent in updatesDir.listSync()) {
        if (ent is File) {
          try {
            ent.deleteSync();
          } catch (_) {}
        }
      }

      final outFile = File('${updatesDir.path}${Platform.pathSeparator}${asset.name}');
      final sink = outFile.openWrite();
      final total = streamed.contentLength ?? asset.sizeBytes;
      var received = 0;

      await for (final chunk in streamed.stream) {
        sink.add(chunk);
        received += chunk.length;
        if (total > 0 && onProgress != null) {
          onProgress((received / total).clamp(0.0, 1.0));
        }
      }
      await sink.flush();
      await sink.close();

      final expectedSha = AppUpdatePolicy.normalizeSha256Digest(asset.digest);
      if (expectedSha != null) {
        final digest = await sha256.bind(outFile.openRead()).first;
        if (digest.toString().toLowerCase() != expectedSha) {
          await outFile.delete();
          throw StateError('SHA-256 校验失败，已拒绝安装');
        }
      }
      return outFile;
    } finally {
      client.close();
    }
  }

  Future<bool> installUpdate(File file) async {
    if (Platform.isAndroid) {
      final canInstall =
          await _channel.invokeMethod<bool>('canRequestPackageInstalls') ?? false;
      if (!canInstall) {
        await _channel.invokeMethod<bool>('openInstallPermissionSettings');
        return false;
      }
      return await _channel.invokeMethod<bool>('installApk', {'filePath': file.path}) ?? false;
    }

    if (Platform.isWindows) {
      final targetDir = await _channel.invokeMethod<String>('getAppDir') ?? '';
      final exeName = await _channel.invokeMethod<String>('getExeName') ?? '';
      final ok = await _channel.invokeMethod<bool>('launchWindowsUpdater', {
            'zipPath': file.path,
            'targetDir': targetDir,
            'exeName': exeName,
          }) ??
          false;
      if (ok) {
        exit(0);
      }
      return ok;
    }
    return false;
  }

  Future<void> openReleasesPage() async {
    final uri = Uri.parse(kReleasesPageUrl);
    await launchUrl(uri, mode: LaunchMode.externalApplication);
  }
}
