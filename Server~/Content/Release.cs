using System.Security.Cryptography;
using EjoyFramework.Core;
using EjoyFramework.Core.Patch;
using EjoyFramework.Core.Resource;
using Microsoft.Net.Http.Headers;

namespace EjoyFramework.Content;

/// <summary>One immutable, verified release per mount. Never translate a request into a filesystem path.</summary>
internal sealed class Release
{
    private record Entry(string Path, long Size, DateTime Modified, EntityTagHeaderValue Tag, bool Immutable);
    private readonly Dictionary<string, Entry> m_Files = new(StringComparer.Ordinal);
    private readonly string m_Root;

    public Release(IConfiguration config)
    {
        string Required(string key) => !string.IsNullOrWhiteSpace(config[key]) ? config[key] :
            throw new InvalidDataException($"Missing {key}.");
        m_Root = Path.GetFullPath(Required("EJOY_CONTENT_ROOT"));
        if (File.Exists(Path.Combine(m_Root, "catalog.json")))
        {
            using var key = RSA.Create();
            key.ImportFromPem(File.ReadAllText(Required("EJOY_PUBLIC_KEY")));
            var policy = new ContentPolicy(Required("EJOY_PLATFORM"), Required("EJOY_BUILD"),
                Version.Parse(Required("EJOY_CLIENT_VERSION")), Required("EJOY_KEY_ID"), key);
            var envelope = Read<SignedContentCatalog>("catalog.json");
            var catalog = policy.Verify(envelope);
            var release = new ContentRelease(policy, new ContentSelection
            {
                Catalog = envelope, OptionalRoots = catalog.Files.Select(f => f.BundleName).ToArray()
            });
            foreach (var (digest, size) in release.Blobs) Add(digest + ".bundle", size, sha: digest);
        }
        else
        {
            if (config.GetValue<bool>("EJOY_PRODUCTION") || config["EJOY_PUBLIC_KEY"] != null)
                throw new InvalidDataException("Signed catalog required.");
            var manifest = Read<AssetManifest>("manifest.json");
            if (manifest.Bundles is not { Count: > 0 }) throw new InvalidDataException("Empty manifest.");
            foreach (var file in manifest.Bundles)
            {
                if (file.Size <= 0 || file.Md5?.Length != 32) throw new InvalidDataException("Missing integrity fields.");
                Add(string.IsNullOrEmpty(file.RelativePath) ? file.Name : file.RelativePath, file.Size, md5: file.Md5);
            }
        }
    }

    private T Read<T>(string name)
    {
        Add(name, null);
        return Utility.Json.ToObject<T>(File.ReadAllText(m_Files[name].Path));
    }

    private FileInfo Resolve(string name)
    {
        string path = m_Root;
        if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0) throw new InvalidDataException("Linked root.");
        foreach (var part in name.Split('/'))
        {
            if (part.Length == 0 || part[0] == '.' || part.Any(c => !char.IsAsciiLetterOrDigit(c) && c is not ('-' or '_' or '.')))
                throw new InvalidDataException("Invalid content path.");
            path = Path.Combine(path, part);
            if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0) throw new InvalidDataException("Linked asset.");
        }
        return new FileInfo(path);
    }

    private void Add(string name, long? size, string md5 = null, string sha = null)
    {
        var file = Resolve(name);
        using var input = file.OpenRead();
        string digest = Convert.ToHexString(SHA256.HashData(input));
        if ((size.HasValue && size != input.Length) || (sha != null && !digest.Equals(sha, StringComparison.OrdinalIgnoreCase)))
            throw new InvalidDataException("Invalid size or digest.");
        if (md5 != null)
        {
            input.Position = 0;
            if (!Convert.ToHexString(MD5.HashData(input)).Equals(md5, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("Invalid legacy bundle digest.");
        }
        m_Files.Add(name, new(file.FullName, input.Length, file.LastWriteTimeUtc, new($"\"{digest}\""), sha != null));
    }

    public IResult Get(string name, HttpResponse response)
    {
        if (name == null || !m_Files.TryGetValue(name, out var entry)) return Results.NotFound();
        try
        {
            var file = Resolve(name);
            if (file.Length != entry.Size || file.LastWriteTimeUtc != entry.Modified) return Results.StatusCode(503);
        }
        catch (Exception error) when (error is IOException or InvalidDataException or UnauthorizedAccessException) { return Results.StatusCode(503); }
        response.Headers.CacheControl = entry.Immutable ? "public,max-age=31536000,immutable" : "no-cache";
        string type = name is "manifest.json" or "catalog.json" ? "application/json" : "application/octet-stream";
        return Results.File(entry.Path, type, lastModified: entry.Modified, entityTag: entry.Tag, enableRangeProcessing: true);
    }
}
