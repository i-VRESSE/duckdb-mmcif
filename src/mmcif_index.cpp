#include "mmcif_index.hpp"

#include "duckdb/common/gzip_file_system.hpp"
#include "duckdb/common/string_util.hpp"

#include <string>

#include "mmcif_file.hpp"
#include "mmcif_file_cache.hpp"

namespace duckdb {

static MmcifFileCache<MmcifIndex> g_index_cache;

shared_ptr<MmcifIndex> MmcifIndex::Load(const string &path, optional_ptr<ClientContext> context,
                                        optional_ptr<const string> data_block) {
	return g_index_cache.Load(path, data_block, [&]() {
		string text = MmcifFile::Read(path, context);
		if (GZipFileSystem::CheckIsZip(text.data(), text.size())) {
			text = GZipFileSystem::UncompressGZIPString(text);
		}
		auto index = shared_ptr<MmcifIndex>(new MmcifIndex(std::move(text)));
		index->Build(data_block);
		return index;
	});
}

void MmcifIndex::InvalidateCache(const string &path) {
	g_index_cache.Invalidate(path);
}

// ---------------------------------------------------------------------------
// Pass 1: line-by-line scan building the category index. No cell strings are
// materialized; only column names, loop byte ranges, and single-tag cell
// offsets are recorded.
// ---------------------------------------------------------------------------

static inline idx_t MmcifTrimStart(const char *base, idx_t line_start, idx_t line_end) {
	while (line_start < line_end && isspace(static_cast<unsigned char>(base[line_start]))) {
		line_start++;
	}
	return line_start;
}

static inline bool MmcifStartsWith(const char *base, idx_t start, idx_t end, const char *word) {
	size_t n = strlen(word);
	if (end - start < (idx_t)n) {
		return false;
	}
	for (idx_t i = 0; i < n; i++) {
		if (tolower(static_cast<unsigned char>(base[start + i])) != word[i]) {
			return false;
		}
	}
	return true;
}

// A bare token that is a tag or reserved word, not a value: the item before it
// has no value.
static bool MmcifIsKeyword(const char *base, idx_t start, idx_t len) {
	idx_t end = start + len;
	return base[start] == '_' || MmcifStartsWith(base, start, end, "loop_") ||
	       MmcifStartsWith(base, start, end, "data_") || MmcifStartsWith(base, start, end, "save_") ||
	       MmcifStartsWith(base, start, end, "global_") || MmcifStartsWith(base, start, end, "stop_");
}

// Split the "_category.item" tag that starts at `start` into (category, item).
// Returns the offset just past the tag, or 0 when it has no '.'.
static idx_t MmcifSplitTag(const char *base, idx_t start, idx_t end, string &category, string &item) {
	idx_t tag_end = start;
	while (tag_end < end && !isspace(static_cast<unsigned char>(base[tag_end]))) {
		tag_end++;
	}
	idx_t dot = start + 1;
	while (dot < tag_end && base[dot] != '.') {
		dot++;
	}
	if (dot >= tag_end) {
		return 0;
	}
	category.assign(base + start + 1, dot - start - 1);
	item.assign(base + dot + 1, tag_end - dot - 1);
	return tag_end;
}

void MmcifIndex::Build(optional_ptr<const string> data_block) {
	const char *base = text.data();
	idx_t size = text.size();
	// Scan tokens so quoted values, comments and semicolon text fields cannot
	// introduce false block boundaries. Keep offsets in the full source buffer
	// so write-back can preserve every unselected block verbatim.
	vector<idx_t> block_starts;
	MmcifValueCursor blocks(base, 0, size);
	const char *token;
	idx_t len;
	bool is_null;
	while (blocks.Next(&token, &len, &is_null)) {
		if (len >= 5 && MmcifStartsWith(token, 0, len, "data_")) {
			data_block_names.emplace_back(token + 5, len - 5);
			block_starts.push_back(token - base);
		}
	}
	idx_t selected = 0;
	if (data_block) {
		bool found = false;
		for (idx_t i = 0; i < data_block_names.size(); i++) {
			if (StringUtil::CIEquals(data_block_names[i], *data_block)) {
				if (found) {
					throw InvalidInputException("mmcif: data block '%s' is ambiguous", *data_block);
				}
				selected = i;
				found = true;
			}
		}
		if (!found) {
			throw InvalidInputException("mmcif: data block '%s' not present in file", *data_block);
		}
	}
	idx_t block_start = 0;
	if (!block_starts.empty()) {
		data_block_name = data_block_names[selected];
		block_start = block_starts[selected];
		if (selected + 1 < block_starts.size()) {
			size = MmcifLineStart(base, block_starts[selected + 1]);
		}
	}

	enum State { TOP, LOOP_HEADER, LOOP_DATA };
	State state = TOP;

	unique_ptr<MmcifCategory> cur;

	auto finalize = [&]() {
		if (cur && !cur->name.empty()) {
			categories.push_back(std::move(cur));
		}
		cur = nullptr;
	};
	// Close a running loop at line_start (the first line that is not loop data).
	auto end_loop = [&](idx_t line_start) {
		if ((state == LOOP_DATA || state == LOOP_HEADER) && cur) {
			cur->data_end = line_start;
		}
		state = TOP;
	};
	// Index of item in cur's columns, appending it when first seen.
	auto column_index = [&](const string &item) -> idx_t {
		for (idx_t i = 0; i < cur->columns.size(); i++) {
			if (cur->columns[i] == item) {
				return i;
			}
		}
		cur->columns.push_back(item);
		return cur->columns.size() - 1;
	};

	idx_t line_start = block_start;
	idx_t skip_to = 0; // when > line_end, the loop jumps to this line start
	while (line_start < size) {
		idx_t line_end = line_start;
		while (line_end < size && base[line_end] != '\n') {
			line_end++;
		}
		idx_t s = MmcifTrimStart(base, line_start, line_end);
		if (s < line_end) {
			char c = base[s];
			if (c == '#') {
				// Comment line: skipped. It does NOT end the loop it sits in -
				// mmCIF comments sit between values, so the rows after a
				// comment still belong to that loop.
			} else if (c == '_') {
				// Tag line.
				string cat, item;
				idx_t tag_end = MmcifSplitTag(base, s, line_end, cat, item);
				if (tag_end == 0) {
					if (state == LOOP_DATA) {
						end_loop(line_start);
					}
				} else if (state == LOOP_HEADER) {
					// Loop header: this line is a column tag.
					if (!cur || cur->name != cat) {
						finalize();
						cur = make_uniq<MmcifCategory>();
						cur->name = cat;
						cur->is_loop = true;
					}
					cur->loop_col_map.push_back(column_index(item));
					// Also anchor an empty loop, which has no first data line.
					cur->data_start = MmcifLineEnd(base, size, line_start);
				} else {
					// Single-tag item "_cat.item value". A running loop ends here:
					// close it while it is still `cur`, because the finalize() below
					// moves it out of data_end's reach.
					end_loop(line_start);
					if (!cur || cur->name != cat) {
						finalize();
						cur = make_uniq<MmcifCategory>();
						cur->name = cat;
					}
					MmcifSingleCell cell;
					cell.col = column_index(item);
					cell.tag_off = s;
					cell.tag_end = tag_end;
					// The value follows the tag on its line or on a later one (wwPDB
					// writes long values, quoted or as a ';' text field, below the tag).
					const char *out;
					idx_t len;
					bool is_null;
					if (MmcifValueCursor(base, tag_end, size).Next(&out, &len, &is_null) &&
					    !MmcifIsKeyword(base, out - base, len)) {
						cell.off = out - base;
						cell.len = len;
						cell.is_null = is_null;
						// Resume after the value, so a value on later lines is not
						// re-read as tags or stray lines.
						skip_to = MmcifLineEnd(base, size, cell.off + len - 1);
					} else {
						// No value before the next tag or keyword: NULL, anchored
						// right after the tag so an UPDATE can write one there.
						cell.off = tag_end;
						cell.len = 0;
						cell.is_null = true;
					}
					cur->singles.push_back(cell);
				}
			} else if (MmcifStartsWith(base, s, line_end, "loop_")) {
				end_loop(line_start);
				finalize();
				state = LOOP_HEADER;
			} else if (MmcifStartsWith(base, s, line_end, "data_")) {
				end_loop(line_start);
				finalize();
			} else if (MmcifStartsWith(base, s, line_end, "save_")) {
				// save_ frame (save_xxx ... save_): not indexed; stop the
				// current loop. The write-back patch keeps its bytes verbatim.
				end_loop(line_start);
				finalize();
			} else if (state == LOOP_HEADER) {
				// First data line of a loop: data begins.
				if (!cur) {
					cur = make_uniq<MmcifCategory>();
					cur->is_loop = true;
				}
				cur->data_start = line_start;
				state = LOOP_DATA;
			} else {
				// Continuation loop data line, or a stray non-tag line at TOP: ignore.
			}
		}
		if (state == LOOP_DATA && base[line_start] == ';') {
			// A text field in loop data: skip it whole, so its lines (blank,
			// or starting with '_' / "loop_") are not read as structure.
			idx_t p = line_end + 1;
			while (p < size && base[p] != ';') {
				p = MmcifLineEnd(base, size, p);
			}
			skip_to = MmcifLineEnd(base, size, p);
		}
		if (skip_to > line_end + 1) {
			line_start = skip_to;
			skip_to = 0;
		} else {
			line_start = line_end + 1; // advance past '\n' (or past EOF)
		}
	}
	end_loop(size); // a loop that runs to the end of the file
	finalize();
}

MmcifCategory *MmcifIndex::FindCategory(const string &name) {
	for (auto &cat : categories) {
		if (StringUtil::CIEquals(cat->name, name)) {
			return cat.get();
		}
	}
	return nullptr;
}

vector<string> MmcifIndex::GetCategoryNames() const {
	vector<string> names;
	for (auto &cat : categories) {
		names.push_back(cat->name);
	}
	return names;
}

idx_t MmcifIndex::GetRowCount(MmcifCategory &cat) {
	// Counting is idempotent: a concurrent first call at worst counts twice.
	auto known = cat.row_count.load();
	if (known != idx_t(-1)) {
		return known;
	}
	idx_t count = 0;
	if (cat.is_loop) {
		// Value-scan the loop range without materializing strings.
		MmcifValueCursor cursor(text.data(), cat.data_start, cat.data_end);
		idx_t loop_ncols = cat.loop_col_map.size();
		const char *out;
		idx_t len;
		bool is_null;
		idx_t consumed = 0;
		while (cursor.Next(&out, &len, &is_null)) {
			consumed++;
			if (consumed == loop_ncols) {
				consumed = 0;
				count++;
			}
		}
		if (consumed != 0) {
			// Partial trailing row: count it.
			count++;
		}
	} else {
		count = 1; // single-tag categories always have exactly one row
	}
	cat.row_count.store(count);
	return count;
}

} // namespace duckdb
