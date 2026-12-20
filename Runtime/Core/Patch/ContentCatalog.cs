using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using EjoyFramework.Core.Resource;

namespace EjoyFramework.Core.Patch
{
    /// <summary>The signature covers the exact UTF-8 catalog JSON, before deserialization.</summary>
    [Serializable]
    public sealed class SignedContentCatalog
    {
        public string KeyId;
        public string Json;
        public string Signature;
    }

    [Serializable]
    public sealed class ContentCatalog
    {
        public int SchemaVersion;
        public long ContentVersion;
        public string MinClientVersion;
        public string MaxClientVersion;
        public string BuildCompatibilityId;
        public AssetManifest Manifest;
        public List<ContentFile> Files;
    }

    [Serializable]
    public sealed class ContentFile
    {
        public string BundleName;
        public string Sha256;
        public bool Optional;
    }

    /// <summary>Trust and compatibility parameters come from the installed player, never from the CDN.</summary>
    public sealed class ContentPolicy
    {
        private readonly string m_Platform, m_Build, m_KeyId;
        private readonly Version m_Client;
        private readonly RSAParameters m_PublicKey;

        public ContentPolicy(string platform, string buildCompatibilityId, Version clientVersion,
            string keyId, RSA publicKey)
        {
            if (string.IsNullOrWhiteSpace(platform) || string.IsNullOrWhiteSpace(buildCompatibilityId) ||
                string.IsNullOrWhiteSpace(keyId)) throw new ArgumentException("Platform, build and signing key ID are required.");
            m_Platform = platform;
            m_Build = buildCompatibilityId;
            m_Client = clientVersion ?? throw new ArgumentNullException(nameof(clientVersion));
            m_KeyId = keyId;
            m_PublicKey = publicKey.ExportParameters(false);
        }

        internal ContentCatalog Verify(SignedContentCatalog source)
        {
            if (source == null || source.KeyId != m_KeyId || string.IsNullOrEmpty(source.Json) ||
                string.IsNullOrEmpty(source.Signature)) throw new InvalidDataException("Missing or untrusted catalog.");
            using var verifier = RSA.Create();
            verifier.ImportParameters(m_PublicKey);
            if (!verifier.VerifyData(Encoding.UTF8.GetBytes(source.Json), Convert.FromBase64String(source.Signature),
                HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1))
                throw new InvalidDataException("Invalid catalog signature.");
            var catalog = Utility.Json.ToObject<ContentCatalog>(source.Json);
            if (catalog == null || catalog.SchemaVersion != 1 || catalog.ContentVersion <= 0 ||
                catalog.Manifest?.Platform != m_Platform || catalog.BuildCompatibilityId != m_Build ||
                !Version.TryParse(catalog.MinClientVersion, out var min) || m_Client < min ||
                !Version.TryParse(catalog.MaxClientVersion, out var max) || m_Client > max)
                throw new InvalidDataException("Incompatible content catalog.");
            return catalog;
        }
    }

    // A release contains a signed catalog plus the optional roots selected on this device.
    [Serializable]
    internal sealed class ContentSelection
    {
        public SignedContentCatalog Catalog;
        public string[] OptionalRoots;
    }

    internal sealed class ContentRelease
    {
        internal readonly ContentSelection Selection;
        internal readonly long Version;
        internal readonly AssetManifest Manifest;
        internal readonly Dictionary<string, long> Blobs = new Dictionary<string, long>(StringComparer.Ordinal);

        internal ContentRelease(ContentPolicy policy, ContentSelection selection)
        {
            Selection = selection;
            var catalog = policy.Verify(selection.Catalog);
            Version = catalog.ContentVersion;
            Manifest = catalog.Manifest;
            if (Manifest.Bundles == null || Manifest.Bundles.Count == 0 || Manifest.Assets == null ||
                catalog.Files == null || catalog.Files.Count != Manifest.Bundles.Count)
                throw new InvalidDataException("Incomplete content catalog.");

            var bundles = new Dictionary<string, BundleInfo>(StringComparer.Ordinal);
            foreach (var bundle in Manifest.Bundles)
            {
                if (bundle == null || string.IsNullOrWhiteSpace(bundle.Name) || bundle.Size <= 0 ||
                    !bundles.TryAdd(bundle.Name, bundle)) throw new InvalidDataException("Invalid or duplicate bundle.");
            }

            var files = new Dictionary<string, ContentFile>(StringComparer.Ordinal);
            foreach (var file in catalog.Files)
            {
                if (file == null || string.IsNullOrEmpty(file.BundleName) || !bundles.ContainsKey(file.BundleName) ||
                    !files.TryAdd(file.BundleName, file) || !IsDigest(file.Sha256))
                    throw new InvalidDataException("Invalid file descriptor.");
            }

            var included = new HashSet<string>(StringComparer.Ordinal);
            void Include(string name)
            {
                if (string.IsNullOrEmpty(name) || !bundles.TryGetValue(name, out var bundle))
                    throw new InvalidDataException("Unknown content dependency: " + name);
                if (!included.Add(name)) return;
                string digest = files[name].Sha256;
                if (Blobs.TryGetValue(digest, out long size) && size != bundle.Size)
                    throw new InvalidDataException("Conflicting blob lengths.");
                Blobs[digest] = bundle.Size;
                bundle.RelativePath = digest + ".bundle";
                if (bundle.Dependencies != null)
                    foreach (string dependency in bundle.Dependencies) Include(dependency);
            }
            foreach (var file in catalog.Files)
                if (!file.Optional) Include(file.BundleName);
            foreach (string name in selection.OptionalRoots ?? Array.Empty<string>()) Include(name);
            if (included.Count == 0) throw new InvalidDataException("No bundles selected.");
            var addresses = new HashSet<string>(StringComparer.Ordinal);
            foreach (var asset in Manifest.Assets)
                if (asset == null || string.IsNullOrWhiteSpace(asset.Name) || !addresses.Add(asset.Name) ||
                    string.IsNullOrEmpty(asset.BundleName) || !bundles.ContainsKey(asset.BundleName))
                    throw new InvalidDataException("Invalid asset mapping.");
            Manifest.Bundles.RemoveAll(b => !included.Contains(b.Name));
            Manifest.Assets.RemoveAll(a => !included.Contains(a.BundleName));
        }

        private static bool IsDigest(string value)
        {
            if (value == null || value.Length != 64) return false;
            foreach (char c in value)
                if (!(c >= 'a' && c <= 'f') && !(c >= '0' && c <= '9')) return false;
            return true;
        }
    }
}
