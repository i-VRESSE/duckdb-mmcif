// Process-level cache of parsed files, so that a file is not read again if it
// did not change.

#pragma once

#include "duckdb/common/mutex.hpp"
#include "duckdb/common/optional_ptr.hpp"
#include "duckdb/common/shared_ptr.hpp"
#include "duckdb/common/string.hpp"
#include "duckdb/common/string_util.hpp"
#include "duckdb/common/unordered_map.hpp"

namespace duckdb {

// Stamp of a local file: identity (device/inode or volume/file index), size,
// and sub-second modification and change times. The change time also moves
// when mtime is restored, so a same-size rewrite within the mtime granularity
// (or an atomic rename over the path) still changes the stamp.
// Returns "" for a remote path, and when the file cannot be stat'd.
string MmcifFileStamp(const string &path);

// Local-file staleness check: stamp differs from the one recorded when the
// cached copy was loaded. Remote paths cannot be cheaply stat'd and are cached
// by path only (may be stale).
bool MmcifFileChanged(const string &path, const string &loaded_stamp);

// Keyed by path and data block. It holds weak pointers, so a file stays in
// memory only while something uses it.
template <class T>
class MmcifFileCache {
public:
	// The cached object, or the result of `load()`. No lock is held during
	// `load`, so two threads can load the same file at the same time.
	template <class FN>
	shared_ptr<T> Load(const string &path, optional_ptr<const string> data_block, FN load) {
		const string key = data_block ? "1" + StringUtil::Lower(*data_block) : "0";
		{
			lock_guard<mutex> l(lock);
			auto &entry = entries[path][key];
			auto cached = entry.object.lock();
			if (cached && !MmcifFileChanged(path, entry.stamp)) {
				return cached;
			}
		}
		// Stamp before reading: a write racing the read then leaves a stamp that no
		// longer matches, so the next Load re-reads instead of trusting this copy.
		auto stamp = MmcifFileStamp(path);
		shared_ptr<T> object = load();
		lock_guard<mutex> l(lock);
		entries[path][key] = Entry {weak_ptr<T>(object), std::move(stamp)};
		return object;
	}

	void Invalidate(const string &path) {
		lock_guard<mutex> l(lock);
		entries.erase(path);
	}

private:
	struct Entry {
		weak_ptr<T> object;
		string stamp;
	};
	mutex lock;
	unordered_map<string, unordered_map<string, Entry>> entries;
};

} // namespace duckdb
