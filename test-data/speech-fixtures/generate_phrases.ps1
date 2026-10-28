# Generate speech WAV fixtures for Vosk integration tests.
# Uses Windows SAPI (System.Speech) — much better recognition accuracy than espeak-ng.
#
# Prerequisites: Windows with "Microsoft David Desktop" voice (ships with Windows)
#
# Usage (from repo root):
#   powershell -ExecutionPolicy Bypass -File test-data\speech-fixtures\generate_phrases.ps1
#
# Output: 24 kHz mono 16-bit PCM WAV files in this directory.
# Checked into git so tests don't require re-generation.
# Re-run only when adding new phrases.

param(
    [string]$Voice = "Microsoft David Desktop",
    [int]$Rate = 0  # -10 (slow) to 10 (fast), 0 = normal
)

$ErrorActionPreference = "Stop"
$outDir = $PSScriptRoot

Add-Type -AssemblyName System.Speech

# phrase -> fixture filename (without .wav)
$fixtures = [ordered]@{
    # ATC
    "request takeoff"       = "atc_request_takeoff_24k"
    "inbound for landing"   = "atc_inbound_for_landing_24k"

    # Carrier (includes short "tomcat ball")
    "request inbound"       = "carrier_request_inbound_24k"
    "tomcat ball"           = "carrier_tomcat_ball_24k"

    # Tanker
    "abort refuel"          = "tanker_abort_refuel_24k"

    # AWACS
    "bogey dope"            = "awacs_bogey_dope_24k"

    # Crew
    "ground power on"       = "crew_ground_power_on_24k"
    "request refueling jet fuel" = "crew_request_refueling_jet_fuel_24k"

    # Flight
    "break right"           = "flight_break_right_24k"
    "return to base"        = "flight_return_to_base_24k"

    # JTAC (includes short "bombs away")
    "ready to copy"         = "jtac_ready_to_copy_24k"
    "bombs away"            = "jtac_bombs_away_24k"

    # Structured commands — recipient prefix + intent body
    "awacs request picture"        = "structured_awacs_request_picture_24k"
    "magic bogey dope"             = "structured_magic_bogey_dope_24k"
    "flight close formation"       = "structured_flight_close_formation_24k"
    "tower request takeoff"        = "structured_tower_request_takeoff_24k"
    "tanker request refuel"        = "structured_tanker_request_refuel_24k"
    "carrier request inbound"      = "structured_carrier_request_inbound_24k"

    # Cue word fixtures — recipient + cue word + target/action
    "flight engage bandits"        = "structured_flight_engage_bandits_24k"
    "flight attack air defenses"   = "structured_flight_attack_air_defenses_24k"

    # Dynamic radio-session grammar fixtures (recipient + optional sender + message)
    "tower enfield one one request takeoff" = "dynamic_atc_tower_enfield_one_one_request_takeoff_24k"
    "arco approaching for refuel"      = "dynamic_tanker_arco_approaching_for_refuel_24k"
    "arco colt approaching for refuel" = "dynamic_tanker_arco_colt_approaching_for_refuel_24k"
    "arco one one approaching for refuel" = "dynamic_tanker_arco_one_one_approaching_for_refuel_24k"
    "arco colt one approaching for refuel" = "dynamic_tanker_arco_colt_one_approaching_for_refuel_24k"
    "arco one one colt one one approaching for refuel" = "dynamic_tanker_arco_one_one_colt_one_one_approaching_for_refuel_24k"
    "magic request picture"            = "dynamic_awacs_magic_request_picture_24k"
    "lincoln request inbound"          = "dynamic_carrier_lincoln_request_inbound_24k"
    "colt close formation"             = "dynamic_flight_colt_close_formation_24k"
}

$fmt = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(
    24000,
    [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen,
    [System.Speech.AudioFormat.AudioChannel]::Mono
)

$generated = 0
$failed = 0

foreach ($phrase in $fixtures.Keys) {
    $name = $fixtures[$phrase]
    $outPath = Join-Path $outDir "$name.wav"

    Write-Host "  [$name] `"$phrase`"" -NoNewline

    try {
        $synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
        $synth.SelectVoice($Voice)
        $synth.Rate = $Rate
        $synth.SetOutputToWaveFile($outPath, $fmt)
        $synth.Speak($phrase)
        $synth.Dispose()

        $size = (Get-Item $outPath).Length
        Write-Host " -> $size bytes" -ForegroundColor Green
        $generated++
    }
    catch {
        Write-Host " FAILED: $_" -ForegroundColor Red
        $failed++
    }
}

Write-Host ""
Write-Host "Done. $generated generated, $failed failed." -ForegroundColor Cyan
Write-Host "Output: $outDir"
