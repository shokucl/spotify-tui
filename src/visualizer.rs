use std::f32::consts::PI;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub const NUM_BANDS: usize = 16;
const FFT_SIZE: usize = 2048;

/// Center frequency labels (Hz) for the 16 logarithmic bands
pub const BAND_LABELS: [&str; NUM_BANDS] = [
  "40", "63", "100", "160", "250", "400", "630", "1k", "1.6k", "2.5k", "4k", "6.3k", "8k", "10k",
  "12k", "16k",
];

/// Frequency range edges (Hz) for each of the 16 bands
const BAND_EDGES: [(f32, f32); NUM_BANDS] = [
  (30.0, 50.0),
  (50.0, 80.0),
  (80.0, 125.0),
  (125.0, 200.0),
  (200.0, 315.0),
  (315.0, 500.0),
  (500.0, 800.0),
  (800.0, 1250.0),
  (1250.0, 2000.0),
  (2000.0, 3150.0),
  (3150.0, 5000.0),
  (5000.0, 7100.0),
  (7100.0, 9000.0),
  (9000.0, 11200.0),
  (11200.0, 14000.0),
  (14000.0, 18000.0),
];

#[derive(Clone, Debug)]
pub struct SpectrumSnapshot {
  pub bars: [f32; NUM_BANDS],
  pub peaks: [f32; NUM_BANDS],
  pub sample_rate: u32,
  pub wasapi_active: bool,
}

impl Default for SpectrumSnapshot {
  fn default() -> Self {
    Self {
      bars: [0.0; NUM_BANDS],
      peaks: [0.0; NUM_BANDS],
      sample_rate: 48_000,
      wasapi_active: false,
    }
  }
}

#[derive(Clone, Debug)]
pub struct AudioVisualizer {
  state: Arc<Mutex<SpectrumSnapshot>>,
}

impl AudioVisualizer {
  pub fn new() -> Self {
    let state = Arc::new(Mutex::new(SpectrumSnapshot::default()));
    let thread_state = Arc::clone(&state);

    thread::spawn(move || {
      capture_loop(thread_state);
    });

    Self { state }
  }

  pub fn snapshot(&self) -> SpectrumSnapshot {
    self
      .state
      .lock()
      .map(|s| s.clone())
      .unwrap_or_default()
  }
}

impl Default for AudioVisualizer {
  fn default() -> Self {
    Self {
      state: Arc::new(Mutex::new(SpectrumSnapshot::default())),
    }
  }
}

/// Iterative in-place radix-2 Cooley-Tukey FFT
fn fft_radix2(re: &mut [f32], im: &mut [f32]) {
  let n = re.len();
  debug_assert!(n.is_power_of_two() && im.len() == n);

  // Bit-reversal permutation
  let mut j = 0usize;
  for i in 1..n {
    let mut bit = n >> 1;
    while j & bit != 0 {
      j ^= bit;
      bit >>= 1;
    }
    j ^= bit;
    if i < j {
      re.swap(i, j);
      im.swap(i, j);
    }
  }

  let mut len = 2;
  while len <= n {
    let half = len >> 1;
    let angle = -2.0 * PI / (len as f32);
    let wlen_re = angle.cos();
    let wlen_im = angle.sin();

    let mut i = 0;
    while i < n {
      let mut w_re = 1.0f32;
      let mut w_im = 0.0f32;
      for k in 0..half {
        let u_re = re[i + k];
        let u_im = im[i + k];
        let v_re = re[i + k + half] * w_re - im[i + k + half] * w_im;
        let v_im = re[i + k + half] * w_im + im[i + k + half] * w_re;

        re[i + k] = u_re + v_re;
        im[i + k] = u_im + v_im;
        re[i + k + half] = u_re - v_re;
        im[i + k + half] = u_im - v_im;

        let next_w_re = w_re * wlen_re - w_im * wlen_im;
        let next_w_im = w_re * wlen_im + w_im * wlen_re;
        w_re = next_w_re;
        w_im = next_w_im;
      }
      i += len;
    }
    len <<= 1;
  }
}

/// Compute normalized [0.0, 1.0] magnitudes across the 16 Hz bands from mono PCM samples
pub fn compute_spectrum_bands(samples: &[f32], sample_rate: u32) -> [f32; NUM_BANDS] {
  let mut re = [0.0f32; FFT_SIZE];
  let mut im = [0.0f32; FFT_SIZE];

  let len = samples.len().min(FFT_SIZE);
  let offset = samples.len().saturating_sub(FFT_SIZE);
  let denom = (FFT_SIZE - 1) as f32;

  for i in 0..len {
    let hann = 0.5 * (1.0 - (2.0 * PI * (i as f32) / denom).cos());
    re[i] = samples[offset + i] * hann;
  }

  fft_radix2(&mut re, &mut im);

  let half = FFT_SIZE / 2;
  let sr = (sample_rate.max(8_000)) as f32;
  let bin_hz = sr / (FFT_SIZE as f32);
  let norm = 2.0 / (FFT_SIZE as f32);

  let mut bands = [0.0f32; NUM_BANDS];
  for (band_idx, &(f_low, f_high)) in BAND_EDGES.iter().enumerate() {
    let mut start_bin = ((f_low / bin_hz).floor() as usize).max(1);
    let mut end_bin = ((f_high / bin_hz).ceil() as usize).min(half - 1);
    if end_bin < start_bin {
      end_bin = start_bin.min(half - 1);
      start_bin = end_bin;
    }

    let mut energy = 0.0f32;
    let mut count = 0u32;
    for k in start_bin..=end_bin {
      let mag = (re[k] * re[k] + im[k] * im[k]).sqrt() * norm;
      energy += mag * mag;
      count += 1;
    }

    let rms = if count > 0 {
      (energy / (count as f32)).sqrt()
    } else {
      0.0
    };

    // Convert to dB with gentle high-frequency perceptual tilt (+1.2 dB per band)
    let db = 20.0 * (rms + 1e-6).log10() + (band_idx as f32) * 1.15;
    // Map roughly [-58 dB .. -10 dB] -> [0.0 .. 1.0]
    let level = ((db + 58.0) / 48.0).max(0.0).min(1.0);
    // Slight gamma curve for punchier visual dynamics
    bands[band_idx] = level.powf(1.15);
  }

  bands
}

fn smooth_update(state: &mut SpectrumSnapshot, target: &[f32; NUM_BANDS], sample_rate: u32, active: bool) {
  state.sample_rate = sample_rate;
  state.wasapi_active = active;
  for i in 0..NUM_BANDS {
    let t = target[i];
    if t > state.bars[i] {
      // Fast attack
      state.bars[i] = state.bars[i] * 0.25 + t * 0.75;
    } else {
      // Smooth decay
      state.bars[i] = (state.bars[i] * 0.80 + t * 0.20).max(0.0);
      if state.bars[i] < 0.01 {
        state.bars[i] = 0.0;
      }
    }

    if state.bars[i] >= state.peaks[i] {
      state.peaks[i] = state.bars[i];
    } else {
      state.peaks[i] = (state.peaks[i] - 0.022).max(state.bars[i]);
    }
  }
}

#[cfg(windows)]
fn capture_loop(state: Arc<Mutex<SpectrumSnapshot>>) {
  loop {
    let _ = run_wasapi_session(&state);
    if let Ok(mut s) = state.lock() {
      let zeros = [0.0f32; NUM_BANDS];
      let sr = s.sample_rate;
      smooth_update(&mut s, &zeros, sr, false);
    }
    thread::sleep(Duration::from_secs(1));
  }
}

#[cfg(windows)]
fn run_wasapi_session(state: &Arc<Mutex<SpectrumSnapshot>>) -> Result<(), i32> {
  use std::ptr::{null, null_mut};
  use winapi::shared::guiddef::IsEqualGUID;
  use winapi::shared::ksmedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, KSDATAFORMAT_SUBTYPE_PCM};
  use winapi::shared::mmreg::{
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_EXTENSIBLE, WAVE_FORMAT_IEEE_FLOAT,
    WAVE_FORMAT_PCM,
  };
  use winapi::shared::winerror::{FAILED, SUCCEEDED};
  const CLSCTX_ALL: u32 = 0x17;
  use winapi::um::audioclient::{
    IAudioCaptureClient, IAudioClient, IID_IAudioCaptureClient, IID_IAudioClient,
    AUDCLNT_BUFFERFLAGS_SILENT,
  };
  use winapi::um::audiosessiontypes::{AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK};
  use winapi::um::combaseapi::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
  use winapi::um::mmdeviceapi::{
    eConsole, eRender, CLSID_MMDeviceEnumerator, IMMDevice, IMMDeviceEnumerator,
  };
  use winapi::um::objbase::COINIT_MULTITHREADED;
  use winapi::Interface;

  unsafe {
    let hr = CoInitializeEx(null_mut(), COINIT_MULTITHREADED);
    let com_initialized = SUCCEEDED(hr);

    struct ComGuard(bool);
    impl Drop for ComGuard {
      fn drop(&mut self) {
        if self.0 {
          unsafe { CoUninitialize() };
        }
      }
    }
    let _com_guard = ComGuard(com_initialized);

    let mut enumerator: *mut IMMDeviceEnumerator = null_mut();
    let iid_enumerator = IMMDeviceEnumerator::uuidof();
    let hr = CoCreateInstance(
      &CLSID_MMDeviceEnumerator,
      null_mut(),
      CLSCTX_ALL,
      &iid_enumerator,
      &mut enumerator as *mut _ as *mut _,
    );
    if FAILED(hr) || enumerator.is_null() {
      return Err(hr);
    }

    let mut device: *mut IMMDevice = null_mut();
    let hr = (*enumerator).GetDefaultAudioEndpoint(eRender, eConsole, &mut device);
    (*enumerator).Release();
    if FAILED(hr) || device.is_null() {
      return Err(hr);
    }

    let mut audio_client: *mut IAudioClient = null_mut();
    let hr = (*device).Activate(
      &IID_IAudioClient,
      CLSCTX_ALL,
      null_mut(),
      &mut audio_client as *mut _ as *mut _,
    );
    (*device).Release();
    if FAILED(hr) || audio_client.is_null() {
      return Err(hr);
    }

    let mut mix_format: *mut WAVEFORMATEX = null_mut();
    let hr = (*audio_client).GetMixFormat(&mut mix_format);
    if FAILED(hr) || mix_format.is_null() {
      (*audio_client).Release();
      return Err(hr);
    }

    let sample_rate = (*mix_format).nSamplesPerSec;
    let channels = ((*mix_format).nChannels as usize).max(1);
    let bits_per_sample = (*mix_format).wBitsPerSample;
    let format_tag = (*mix_format).wFormatTag;

    let is_float = if format_tag == WAVE_FORMAT_IEEE_FLOAT {
      true
    } else if format_tag == WAVE_FORMAT_EXTENSIBLE {
      let ext = mix_format as *const WAVEFORMATEXTENSIBLE;
      let sub_format = std::ptr::addr_of!((*ext).SubFormat).read_unaligned();
      IsEqualGUID(&sub_format, &KSDATAFORMAT_SUBTYPE_IEEE_FLOAT)
    } else {
      false
    };

    let is_pcm = if format_tag == WAVE_FORMAT_PCM {
      true
    } else if format_tag == WAVE_FORMAT_EXTENSIBLE {
      let ext = mix_format as *const WAVEFORMATEXTENSIBLE;
      let sub_format = std::ptr::addr_of!((*ext).SubFormat).read_unaligned();
      IsEqualGUID(&sub_format, &KSDATAFORMAT_SUBTYPE_PCM)
    } else {
      false
    };

    // 200ms loopback buffer
    let hr = (*audio_client).Initialize(
      AUDCLNT_SHAREMODE_SHARED,
      AUDCLNT_STREAMFLAGS_LOOPBACK,
      2_000_000,
      0,
      mix_format,
      null(),
    );
    CoTaskMemFree(mix_format as *mut _);
    if FAILED(hr) {
      (*audio_client).Release();
      return Err(hr);
    }

    let mut capture_client: *mut IAudioCaptureClient = null_mut();
    let hr = (*audio_client).GetService(
      &IID_IAudioCaptureClient,
      &mut capture_client as *mut _ as *mut _,
    );
    if FAILED(hr) || capture_client.is_null() {
      (*audio_client).Release();
      return Err(hr);
    }

    let hr = (*audio_client).Start();
    if FAILED(hr) {
      (*capture_client).Release();
      (*audio_client).Release();
      return Err(hr);
    }

    let mut ring = vec![0.0f32; FFT_SIZE];
    let mut silent_ticks = 0u32;

    loop {
      thread::sleep(Duration::from_millis(16));

      let mut packet_len = 0u32;
      let hr = (*capture_client).GetNextPacketSize(&mut packet_len);
      if FAILED(hr) {
        break;
      }

      let mut got_audio = false;

      while packet_len > 0 {
        let mut data_ptr: *mut u8 = null_mut();
        let mut num_frames = 0u32;
        let mut flags = 0u32;
        let hr = (*capture_client).GetBuffer(
          &mut data_ptr,
          &mut num_frames,
          &mut flags,
          null_mut(),
          null_mut(),
        );
        if FAILED(hr) {
          (*audio_client).Stop();
          (*capture_client).Release();
          (*audio_client).Release();
          return Err(hr);
        }

        let frames = num_frames as usize;
        if frames > 0 {
          let mut mono = Vec::with_capacity(frames);
          if (flags & AUDCLNT_BUFFERFLAGS_SILENT) != 0 || data_ptr.is_null() {
            mono.resize(frames, 0.0);
          } else if is_float && bits_per_sample == 32 {
            let slice = std::slice::from_raw_parts(data_ptr as *const f32, frames * channels);
            for f in 0..frames {
              let mut sum = 0.0f32;
              for ch in 0..channels {
                sum += slice[f * channels + ch];
              }
              mono.push(sum / (channels as f32));
            }
            got_audio = true;
          } else if is_pcm && bits_per_sample == 16 {
            let slice = std::slice::from_raw_parts(data_ptr as *const i16, frames * channels);
            for f in 0..frames {
              let mut sum = 0.0f32;
              for ch in 0..channels {
                sum += (slice[f * channels + ch] as f32) / 32768.0;
              }
              mono.push(sum / (channels as f32));
            }
            got_audio = true;
          } else {
            mono.resize(frames, 0.0);
          }

          if mono.len() >= FFT_SIZE {
            let start = mono.len() - FFT_SIZE;
            ring.copy_from_slice(&mono[start..]);
          } else {
            let keep = FFT_SIZE - mono.len();
            ring.copy_within(mono.len().., 0);
            ring[keep..].copy_from_slice(&mono);
          }
        }

        let _ = (*capture_client).ReleaseBuffer(num_frames);

        packet_len = 0;
        let hr = (*capture_client).GetNextPacketSize(&mut packet_len);
        if FAILED(hr) {
          break;
        }
      }

      if got_audio {
        silent_ticks = 0;
        let bands = compute_spectrum_bands(&ring, sample_rate);
        if let Ok(mut s) = state.lock() {
          smooth_update(&mut s, &bands, sample_rate, true);
        }
      } else {
        silent_ticks = silent_ticks.saturating_add(1);
        if silent_ticks >= 3 {
          let zeros = [0.0f32; NUM_BANDS];
          if let Ok(mut s) = state.lock() {
            smooth_update(&mut s, &zeros, sample_rate, true);
          }
        }
      }
    }

    (*audio_client).Stop();
    (*capture_client).Release();
    (*audio_client).Release();
    Ok(())
  }
}

#[cfg(not(windows))]
fn capture_loop(_state: Arc<Mutex<SpectrumSnapshot>>) {}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn fft_detects_1khz_sine_wave() {
    let sr = 48_000u32;
    let freq = 1000.0f32;
    let samples: Vec<f32> = (0..FFT_SIZE)
      .map(|i| 0.5 * (2.0 * PI * freq * (i as f32) / (sr as f32)).sin())
      .collect();

    let bands = compute_spectrum_bands(&samples, sr);
    // Band index 7 is 800..1250 Hz (center 1kHz)
    let peak_band = bands
      .iter()
      .enumerate()
      .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
      .unwrap()
      .0;
    assert_eq!(peak_band, 7);
    assert!(bands[7] > 0.5);
  }
}
