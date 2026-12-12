using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;
using System.Text;

try
{
    var types = new StringBuilder();
    using var file = File.OpenRead(args[0]);
    using var pe = new PEReader(file);
    var reader = pe.GetMetadataReader();
    foreach (var handle in reader.GetAssemblyDefinition().GetCustomAttributes())
    {
        var attribute = reader.GetCustomAttribute(handle);
        if (attribute.Constructor.Kind != HandleKind.MemberReference) continue;
        var constructor = reader.GetMemberReference((MemberReferenceHandle)attribute.Constructor);
        if (constructor.Parent.Kind != HandleKind.TypeReference) continue;
        var type = reader.GetTypeReference((TypeReferenceHandle)constructor.Parent);
        if (!reader.StringComparer.Equals(type.Name, "AssemblyMetadataAttribute")
            || !reader.StringComparer.Equals(type.Namespace, "System.Reflection")) continue;

        var data = reader.GetBlobReader(attribute.Value);
        if (data.ReadUInt16() == 1 && data.ReadSerializedString() == "Skathi.NativeTypes")
            types.Append(data.ReadSerializedString());
    }
    for (int i = 2; i < args.Length; i++)
        types.Append(File.ReadAllText(args[i]).TrimEnd()).Append('\n');

    var output = types.ToString();
    if (!File.Exists(args[1]) || File.ReadAllText(args[1]) != output)
        File.WriteAllText(args[1], output);
    return 0;
}
catch (Exception error) when (error is IOException or BadImageFormatException or UnauthorizedAccessException)
{
    Console.Error.WriteLine($"Cannot write Skathi module types. Check the assembly and SkathiModuleTypes paths. {error.Message}");
    return 1;
}
