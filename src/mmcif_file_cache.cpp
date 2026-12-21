#include "mmcif_file_cache.hpp"

#include "mmcif_file.hpp"

#ifdef _WIN32
#include "duckdb/common/windows.hpp"
#include "duckdb/common/windows_util.hpp"
#else
#include <sys/stat.h>
#endif

namespace duckdb {

string MmcifFileStamp(const string &path) {
	if (MmcifFile::IsRemotePath(path)) {
		return "";
	}
#ifdef _WIN32
	auto wpath = WindowsUtil::UTF8ToUnicode(path.c_str());
	HANDLE handle =
	    CreateFileW(wpath.c_str(), FILE_READ_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
	                nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
	if (handle == INVALID_HANDLE_VALUE) {
		return "";
	}
	BY_HANDLE_FILE_INFORMATION info;
	FILE_BASIC_INFO basic;
	bool ok = GetFileInformationByHandle(handle, &info) &&
	          GetFileInformationByHandleEx(handle, FileBasicInfo, &basic, sizeof(basic));
	CloseHandle(handle);
	if (!ok) {
		return "";
	}
	return StringUtil::Format("win|%llu|%llu|%llu|%lld|%lld", (unsigned long long)info.dwVolumeSerialNumber,
	                          ((unsigned long long)info.nFileIndexHigh << 32) | info.nFileIndexLow,
	                          ((unsigned long long)info.nFileSizeHigh << 32) | info.nFileSizeLow,
	                          (long long)basic.LastWriteTime.QuadPart, (long long)basic.ChangeTime.QuadPart);
#else
	struct stat st;
	if (stat(path.c_str(), &st) != 0) {
		return "";
	}
#ifdef __APPLE__
	auto mtime_ns = (long long)st.st_mtimespec.tv_nsec;
	auto ctime_ns = (long long)st.st_ctimespec.tv_nsec;
#else
	auto mtime_ns = (long long)st.st_mtim.tv_nsec;
	auto ctime_ns = (long long)st.st_ctim.tv_nsec;
#endif
	return StringUtil::Format("posix|%llu|%llu|%lld|%lld.%lld|%lld.%lld", (unsigned long long)st.st_dev,
	                          (unsigned long long)st.st_ino, (long long)st.st_size, (long long)st.st_mtime, mtime_ns,
	                          (long long)st.st_ctime, ctime_ns);
#endif
}

bool MmcifFileChanged(const string &path, const string &loaded_stamp) {
	if (MmcifFile::IsRemotePath(path)) {
		return false;
	}
	auto now = MmcifFileStamp(path);
	return now.empty() || now != loaded_stamp; // missing file -> changed
}

} // namespace duckdb
