using System.Text.Json;
using EjoyFramework.Core;

namespace EjoyFramework.Content;

// Match the field-based wire format used by Unity and the shared ContentPolicy.
internal sealed class ContentJson : Utility.Json.IJsonHelper
{
    private static readonly JsonSerializerOptions Options = new() { IncludeFields = true };
    public T ToObject<T>(string json) => JsonSerializer.Deserialize<T>(json, Options);
    public object ToObject(Type type, string json) => JsonSerializer.Deserialize(json, type, Options);
    public string ToJson(object value) => JsonSerializer.Serialize(value, Options);
}
