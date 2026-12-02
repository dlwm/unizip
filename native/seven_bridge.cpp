#include "seven_bridge.h"
#include "C/7zVersion.h"
#include "CPP/Common/MyWindows.h"
#include "CPP/Common/MyCom.h"
#include "CPP/Windows/PropVariant.h"
#include "CPP/7zip/Archive/IArchive.h"
#include "CPP/7zip/IPassword.h"
#include <algorithm>
#include <cwchar>
#include <memory>

STDAPI CreateObject(const GUID *, const GUID *, void **);
#ifdef _WIN32
#define UZ_API extern "C" __declspec(dllexport)
#else
#define UZ_API extern "C" __attribute__((visibility("default")))
#endif

namespace {

using NWindows::NCOM::CPropVariant;
using namespace NArchive::NExtract;

class InputStream final : public IInStream, public IStreamGetSize, public CMyUnknownImp {
  Z7_IFACES_IMP_UNK_2(IInStream, IStreamGetSize)
  Z7_IFACE_COM7_IMP(ISequentialInStream)

  UzInput input;

public:
  explicit InputStream(const UzInput &value) : input(value) {}
  ~InputStream() { input.close(input.context); }
};

Z7_COM7F_IMF(InputStream::Read(void *data, UInt32 size, UInt32 *processed)) {
  uint32_t actual = 0;
  const int result = input.read(input.context, data, size, &actual);
  if (processed) *processed = actual;
  return result ? E_FAIL : S_OK;
}

Z7_COM7F_IMF(InputStream::Seek(Int64 offset, UInt32 origin, UInt64 *position)) {
  uint64_t actual = 0;
  const int result = input.seek(input.context, offset, origin, &actual);
  if (position) *position = actual;
  return result ? E_FAIL : S_OK;
}

Z7_COM7F_IMF(InputStream::GetSize(UInt64 *size)) {
  *size = input.length;
  return S_OK;
}

class OpenCallback final : public IArchiveOpenCallback, public IArchiveOpenVolumeCallback,
                           public ICryptoGetTextPassword, public CMyUnknownImp {
  Z7_IFACES_IMP_UNK_3(IArchiveOpenCallback, IArchiveOpenVolumeCallback, ICryptoGetTextPassword)

  const wchar_t *name;
  const wchar_t *password;
  UzVolume volume;
  UInt64 size;

public:
  bool asked = false;
  bool input_error = false;
  OpenCallback(const wchar_t *n, const wchar_t *p, UzVolume v, UInt64 s)
      : name(n), password(p), volume(v), size(s) {}
};

Z7_COM7F_IMF(OpenCallback::SetTotal(const UInt64 *, const UInt64 *)) { return S_OK; }
Z7_COM7F_IMF(OpenCallback::SetCompleted(const UInt64 *, const UInt64 *)) { return S_OK; }

Z7_COM7F_IMF(OpenCallback::GetProperty(PROPID id, PROPVARIANT *value)) {
  CPropVariant prop;
  if (id == kpidName) prop = name;
  if (id == kpidSize) prop = size;
  return prop.Detach(value);
}

Z7_COM7F_IMF(OpenCallback::GetStream(const wchar_t *name, IInStream **stream)) {
  *stream = nullptr;
  UzInput input{};
  const int result = volume.open(volume.context, name, &input);
  if (result > 0) return S_FALSE;
  if (result < 0) { input_error = true; return E_ABORT; }
  auto *implementation = new(std::nothrow) InputStream(input);
  if (!implementation) { input.close(input.context); return E_OUTOFMEMORY; }
  *stream = implementation;
  (*stream)->AddRef();
  return S_OK;
}

Z7_COM7F_IMF(OpenCallback::CryptoGetTextPassword(BSTR *out)) {
  asked = true;
  *out = nullptr;
  if (!password) return E_ABORT;
  *out = SysAllocString(password);
  return *out ? S_OK : E_OUTOFMEMORY;
}

class OutputStream final : public ISequentialOutStream, public CMyUnknownImp {
  Z7_IFACES_IMP_UNK_1(ISequentialOutStream)

  UzOutput output;
public:
  explicit OutputStream(UzOutput value) : output(value) {}
};

Z7_COM7F_IMF(OutputStream::Write(const void *data, UInt32 size, UInt32 *processed)) {
  if (processed) *processed = 0;
  if (size && output.write(output.context, data, size)) return E_ABORT;
  if (processed) *processed = size;
  return S_OK;
}

class ExtractCallback final : public IArchiveExtractCallback, public ICryptoGetTextPassword,
                              public CMyUnknownImp {
  Z7_IFACES_IMP_UNK_2(IArchiveExtractCallback, ICryptoGetTextPassword)
  Z7_IFACE_COM7_IMP(IProgress)

  const wchar_t *password;
  UzOutput output;
  const uint32_t *indices;
  uint32_t count;
  uint32_t index = 0;
  bool requested = false;
  bool writing = false;

public:
  int status = 0;
  bool asked = false;
  ExtractCallback(const wchar_t *p, UzOutput o, const uint32_t *items, uint32_t size)
    : password(p), output(o), indices(items), count(size) {}
};

Z7_COM7F_IMF(ExtractCallback::SetTotal(UInt64)) { return S_OK; }
Z7_COM7F_IMF(ExtractCallback::SetCompleted(const UInt64 *)) { return S_OK; }
Z7_COM7F_IMF(ExtractCallback::PrepareOperation(Int32)) { return S_OK; }

Z7_COM7F_IMF(ExtractCallback::GetStream(UInt32 item, ISequentialOutStream **out, Int32 mode)) {
  *out = nullptr;
  writing = false;
  index = item;
  requested = std::binary_search(indices, indices + count, item);
  if (mode != NAskMode::kExtract || !requested) return S_OK;
  if (output.begin(output.context, index)) { status = 4; return E_ABORT; }
  auto *stream = new(std::nothrow) OutputStream(output);
  if (!stream) return E_OUTOFMEMORY;
  *out = stream;
  (*out)->AddRef();
  writing = true;
  return S_OK;
}

Z7_COM7F_IMF(ExtractCallback::SetOperationResult(Int32 result)) {
  // 7z may switch a requested item to test mode when decoding fails before it can open an output stream.
  if (requested && result != NOperationResult::kOK) {
    status = result == NOperationResult::kWrongPassword ||
        (asked && (result == NOperationResult::kCRCError || result == NOperationResult::kDataError)) ? 2 : 3;
    return E_ABORT;
  }
  if (!writing) return S_OK;
  writing = false;
  if (output.end(output.context, index)) { status = 4; return E_ABORT; }
  return S_OK;
}

Z7_COM7F_IMF(ExtractCallback::CryptoGetTextPassword(BSTR *out)) {
  asked = true;
  *out = nullptr;
  if (!password) { status = 2; return E_ABORT; }
  *out = SysAllocString(password);
  return *out ? S_OK : E_OUTOFMEMORY;
}

struct Archive {
  CMyComPtr<IInArchive> split;
  CMyComPtr<IInArchive> handler;
  CMyComPtr<IInStream> input;
  CMyComPtr<IArchiveOpenCallback> callback;
  UInt32 count = 0;

  ~Archive() {
    if (handler) handler->Close();
    if (split) split->Close();
  }
};

GUID format_id(uint8_t format) {
  return {0x23170F69, 0x40C1, 0x278A, {0x10, 0x00, 0x00, 0x01, 0x10, format, 0, 0}};
}

HRESULT create(uint8_t format, CMyComPtr<IInArchive> &archive) {
  const GUID clsid = format_id(format);
  return CreateObject(&clsid, &IID_IInArchive, reinterpret_cast<void **>(&archive));
}

int open_status(HRESULT result, const OpenCallback &callback) {
  if (callback.input_error) return 4;
  if (callback.asked) return 2;
  return result == S_FALSE ? 1 : 3;
}

bool is_set(IInArchive *archive, UInt32 index, PROPID prop_id) {
  CPropVariant value;
  if (archive->GetProperty(index, prop_id, &value) != S_OK) return true;
  switch (value.vt) {
    case VT_EMPTY: return false;
    case VT_BOOL: return value.boolVal != VARIANT_FALSE;
    case VT_BSTR: return SysStringLen(value.bstrVal) != 0;
    default: return true;
  }
}

bool bad_mode(UInt32 mode) {
  const UInt32 type = mode & 0170000;
  return type && type != 0100000 && type != 0040000;
}
}

UZ_API unsigned uz7_version() { return MY_VER_MAJOR * 100 + MY_VER_MINOR; }
UZ_API const char *uz7_build_identity() { return "unizip7/" MY_VERSION_NUMBERS; }

UZ_API void *uz7_open(UzInput input, UzVolume volume, const wchar_t *name, const wchar_t *password,
                     uint8_t format, uint8_t is_split, int *status) {
  *status = 3;
  std::unique_ptr<InputStream> temporary(new(std::nothrow) InputStream(input));
  if (!temporary) { input.close(input.context); return nullptr; }
  try {
    std::unique_ptr<Archive> archive(new Archive());
    archive->input = temporary.release();
    auto *callback = new OpenCallback(name, password, volume, input.length);
    archive->callback = callback;
    CMyComPtr<IInStream> source = archive->input;
    const UInt64 search = 4 * 1024 * 1024;
    if (is_split) {
      if (create(0xEA, archive->split) != S_OK) return nullptr;
      auto result = archive->split->Open(source, &search, callback);
      if (result != S_OK) { *status = open_status(result, *callback); return nullptr; }
      CMyComPtr<IInArchiveGetStream> split_stream;
      if (archive->split.QueryInterface(IID_IInArchiveGetStream, &split_stream) != S_OK) return nullptr;
      CMyComPtr<ISequentialInStream> joined;
      if (split_stream->GetStream(0, &joined) != S_OK || !joined) return nullptr;
      source.Release();
      if (joined.QueryInterface(IID_IInStream, &source) != S_OK) return nullptr;
    }
    if (create(format, archive->handler) != S_OK) { *status = 1; return nullptr; }
    const auto result = archive->handler->Open(source, &search, callback);
    if (result != S_OK) { *status = open_status(result, *callback); return nullptr; }
    CPropVariant flags;
    if (archive->handler->GetArchiveProperty(kpidErrorFlags, &flags) != S_OK) return nullptr;
    if (flags.vt == VT_UI4 && flags.ulVal != 0) {
      *status = callback->asked ? 2 : 3;
      return nullptr;
    }
    if (archive->handler->GetNumberOfItems(&archive->count) != S_OK) return nullptr;
    *status = 0;
    return archive.release();
  } catch (...) { return nullptr; }
}

UZ_API void uz7_close(void *archive) { delete static_cast<Archive *>(archive); }

UZ_API uint32_t uz7_count(void *archive) { return static_cast<Archive *>(archive)->count; }

UZ_API int uz7_meta(void *arc, uint32_t index, wchar_t *path, uint32_t capacity, UzMeta *meta) {
  try {
    auto *archive = static_cast<Archive *>(arc)->handler.Interface();
    if (is_set(archive, index, kpidIsDir)) meta->flags |= 1;
    if (is_set(archive, index, kpidEncrypted)) meta->flags |= 4;
    if (is_set(archive, index, kpidSymLink) || is_set(archive, index, kpidHardLink) ||
        is_set(archive, index, kpidCopyLink) || is_set(archive, index, kpidNtReparse) ||
        is_set(archive, index, kpidIsAltStream) || is_set(archive, index, kpidIsDeleted))
      meta->flags |= 2;

    CPropVariant value;
    if (archive->GetProperty(index, kpidPosixAttrib, &value) != S_OK) return 3;
    if (value.vt == VT_UI4 && bad_mode(value.ulVal)) meta->flags |= 2;
    if (archive->GetProperty(index, kpidAttrib, &value) != S_OK) return 3;
    if (value.vt == VT_UI4 && ((value.ulVal & 0x400) || ((value.ulVal & 0x8000) && bad_mode(value.ulVal >> 16))))
      meta->flags |= 2;

    if (archive->GetProperty(index, kpidSize, &value) != S_OK) return 3;
    if (value.vt == VT_UI8) { meta->flags |= 8; meta->size = value.uhVal.QuadPart; }
    if (value.vt == VT_UI4) { meta->flags |= 8; meta->size = value.ulVal; }
    if (archive->GetProperty(index, kpidMTime, &value) != S_OK) return 3;
    if (value.vt == VT_FILETIME) {
      uint64_t ticks = (static_cast<uint64_t>(value.filetime.dwHighDateTime) << 32) | value.filetime.dwLowDateTime;
      meta->modified = static_cast<int64_t>(ticks / 10000000) - 11644473600ll;
      meta->flags |= 16;
    }
    if (archive->GetProperty(index, kpidPath, &value) != S_OK) return 3;
    if (value.vt != VT_BSTR || !value.bstrVal || SysStringLen(value.bstrVal) == 0) {
      if (archive->GetProperty(index, kpidName, &value) != S_OK) return 3;
    }
    if (value.vt == VT_BSTR && value.bstrVal) {
      meta->length = SysStringLen(value.bstrVal);
      const auto count = meta->length < capacity ? meta->length : capacity;
      std::wmemcpy(path, value.bstrVal, count);
    }
    return 0;
  } catch (...) { return 3; }
}

UZ_API int uz7_extract(void *arc, const uint32_t *indices, uint32_t count, UzOutput output, const wchar_t *password) {
  try {
    if (!count) return 0;
    auto *archive = static_cast<Archive *>(arc);
    auto *implementation = new ExtractCallback(password, output, indices, count);
    const CMyComPtr<IArchiveExtractCallback> callback(implementation);
    const auto result = archive->handler->Extract(indices, count, false, callback);
    if (implementation->status) return implementation->status;
    return result == S_OK ? 0 : implementation->asked ? 2 : 3;
  } catch (...) { return 3; }
}

namespace {

class WritableArchive final : public IOutStream, public CMyUnknownImp {
  Z7_IFACES_IMP_UNK_1(IOutStream)
  Z7_IFACE_COM7_IMP(ISequentialOutStream)

  UzCreateCallbacks callbacks;

public:
  explicit WritableArchive(UzCreateCallbacks value) : callbacks(value) {}
};

Z7_COM7F_IMF(WritableArchive::Write(const void *data, UInt32 size, UInt32 *processed)) {
  if (processed) *processed = 0;
  if (size && callbacks.write(callbacks.context, data, size)) return E_ABORT;
  if (processed) *processed = size;
  return S_OK;
}

Z7_COM7F_IMF(WritableArchive::Seek(Int64 offset, UInt32 origin, UInt64 *position)) {
  uint64_t actual = 0;
  if (callbacks.seek(callbacks.context, offset, origin, &actual)) return E_ABORT;
  if (position) *position = actual;
  return S_OK;
}

Z7_COM7F_IMF(WritableArchive::SetSize(UInt64 size)) {
  return callbacks.resize(callbacks.context, size) ? E_ABORT : S_OK;
}

class UpdateCallback final : public IArchiveUpdateCallback, public ICryptoGetTextPassword2, public CMyUnknownImp {
  Z7_IFACES_IMP_UNK_2(IArchiveUpdateCallback, ICryptoGetTextPassword2)
  Z7_IFACE_COM7_IMP(IProgress)

  const UzCreateItem *items;
  UInt32 count;
  const wchar_t *password;
  UzCreateCallbacks callbacks;

public:
  UpdateCallback(const UzCreateItem *list, UInt32 length, const wchar_t *secret, UzCreateCallbacks value)
    : items(list), count(length), password(secret), callbacks(value) {}
};

Z7_COM7F_IMF(UpdateCallback::SetTotal(UInt64)) { return S_OK; }

Z7_COM7F_IMF(UpdateCallback::SetCompleted(const UInt64 *bytes)) {
  return bytes && callbacks.progress(callbacks.context, *bytes) ? E_ABORT : S_OK;
}

Z7_COM7F_IMF(UpdateCallback::GetUpdateItemInfo(UInt32 index, Int32 *data, Int32 *props, UInt32 *previous)) {
  if (index >= count) return E_INVALIDARG;
  if (data) *data = 1;
  if (props) *props = 1;
  if (previous) *previous = UInt32(-1);
  return S_OK;
}

Z7_COM7F_IMF(UpdateCallback::GetProperty(UInt32 index, PROPID id, PROPVARIANT *value)) {
  if (index >= count) return E_INVALIDARG;
  try {
    const auto &item = items[index];
    CPropVariant prop;
    switch (id) {
      case kpidPath: prop = item.path; break;
      case kpidIsDir: prop = item.directory != 0; break;
      case kpidIsAnti: prop = false; break;
      case kpidSize: prop = static_cast<UInt64>(item.size); break;
      case kpidMTime:
        if (item.mtime) {
          const FILETIME time = {static_cast<DWORD>(item.mtime), static_cast<DWORD>(item.mtime >> 32)};
          prop = time;
        }
        break;
    }
    return prop.Detach(value);
  } catch (...) { return E_FAIL; }
}

Z7_COM7F_IMF(UpdateCallback::GetStream(UInt32 index, ISequentialInStream **stream)) {
  *stream = nullptr;
  if (index >= count) return E_INVALIDARG;
  if (items[index].directory) return S_OK;
  UzInput input{};
  if (callbacks.open(callbacks.context, index, &input)) return E_ABORT;
  auto *implementation = new(std::nothrow) InputStream(input);
  if (!implementation) { input.close(input.context); return E_OUTOFMEMORY; }
  *stream = implementation;
  (*stream)->AddRef();
  return S_OK;
}

Z7_COM7F_IMF(UpdateCallback::SetOperationResult(Int32 result)) {
  return result == NArchive::NUpdate::NOperationResult::kOK ? S_OK : E_FAIL;
}

Z7_COM7F_IMF(UpdateCallback::CryptoGetTextPassword2(Int32 *defined, BSTR *value)) {
  *defined = 1;
  *value = SysAllocString(password);
  return *value ? S_OK : E_OUTOFMEMORY;
}

}

UZ_API int uz7_create(const UzCreateItem *items, uint32_t count, const wchar_t *password,
                      uint8_t level, uint8_t encrypt_names, UzCreateCallbacks callbacks) {
  if (!items || !count || !password || !*password || level > 9) return 1;
  try {
    const GUID clsid = format_id(0x07);
    CMyComPtr<IOutArchive> archive;
    if (CreateObject(&clsid, &IID_IOutArchive, reinterpret_cast<void **>(&archive)) != S_OK) return 3;
    CMyComPtr<ISetProperties> properties;
    if (archive.QueryInterface(IID_ISetProperties, &properties) != S_OK) return 3;
    const wchar_t *names[] = {L"x", L"he", L"mt"};
    CPropVariant values[] = {CPropVariant(static_cast<UInt32>(level)),
                             CPropVariant(encrypt_names != 0), CPropVariant(static_cast<UInt32>(2))};
    if (properties->SetProperties(names, values, 3) != S_OK) return 3;
    const CMyComPtr<IOutStream> output(new WritableArchive(callbacks));
    const CMyComPtr<IArchiveUpdateCallback> update(new UpdateCallback(items, count, password, callbacks));
    return archive->UpdateItems(output, count, update) == S_OK ? 0 : 3;
  } catch (...) { return 3; }
}
