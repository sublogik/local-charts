# Windows release operator only. This key can announce a public version, never sign a binary.
# The software KSP holds the private key under this Windows user. Only the public key is exported.
using namespace System.Security.Cryptography
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
function Open-NoticeSigner([switch]$Initialize) {
    $name = 'Sublogik.LocalCharts.ReleaseNotices.V1'
    $provider = [CngProvider]::MicrosoftSoftwareKeyStorageProvider
    if ([CngKey]::Exists($name,$provider)) {
        $key = [CngKey]::Open($name,$provider)
    } elseif ($Initialize) {
        $properties = [CngKeyCreationParameters]::new()
        $properties.Provider = $provider
        $properties.ExportPolicy = [CngExportPolicies]::None
        $properties.KeyUsage = [CngKeyUsages]::Signing
        $key = [CngKey]::Create([CngAlgorithm]::ECDsaP256,$name,$properties)
    } else {
        throw 'The Windows user who initialized the release channel must announce releases.'
    }
    try {
        if ($key.Algorithm -ne [CngAlgorithm]::ECDsaP256 -or $key.ExportPolicy -ne [CngExportPolicies]::None) {
            throw 'The release key does not match the publisher configuration.'
        }
        return [ECDsaCng]::new($key)
    } finally {
        $key.Dispose()
    }
}
function Get-NoticeSignature([ECDsa]$Signer,[string]$Version) {
    $data = [Text.Encoding]::ASCII.GetBytes('local-charts/windows/stable/v1/'+$Version)
    $signature = $Signer.SignData($data,[HashAlgorithmName]::SHA256,[DSASignatureFormat]::IeeeP1363FixedFieldConcatenation)
    [Convert]::ToBase64String($signature)
}
