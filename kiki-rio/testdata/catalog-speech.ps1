param([Parameter(Mandatory)][string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$outputPath = (Resolve-Path -LiteralPath $OutputDirectory).Path
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$format = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(
    24000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen,
    [System.Speech.AudioFormat.AudioChannel]::Mono)
$prompts = @{
    full = 'Use the garden sensor tool to read the temperature in Paris. Set the detailed option to true.'
    short = 'Use the garden sensor tool to read the temperature in Paris. Leave the optional detail argument unspecified.'
    core = 'Please use the mission time tool and tell me the current mission time.'
}
try {
    foreach ($name in $prompts.Keys) {
        $stream = [IO.File]::Create((Join-Path $outputPath "$name.pcm"))
        try {
            $synth.SetOutputToAudioStream($stream, $format)
            $synth.Speak($prompts[$name])
            $synth.SetOutputToNull()
        } finally {
            $stream.Dispose()
        }
    }
} finally {
    $synth.Dispose()
}
