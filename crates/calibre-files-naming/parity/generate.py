# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Write calibre's own lpath for every corpus book, one JSON fixture per book.

Runs in calibre's interpreter: ``calibre-debug -e generate.py <fixtures-dir>``, with LANG=C.UTF-8
and a scratch CALIBRE_CONFIG_DIRECTORY. Each book is added to a fresh library with ``calibredb
add``, as a user would add a loose file, and the wireless driver then names it with the flat
template, a 37-byte extension path length and an empty application id.
"""

import json
import re
import subprocess
import sys
import tempfile
import zipfile
from collections.abc import Callable
from pathlib import Path
from typing import NamedTuple

from calibre.devices.smart_device_app.driver import SMART_DEVICE_APP
from calibre.library import db

TEMPLATE = '{title} - {authors}'
EXTENSION_PATH_LENGTH = 37
CONTAINER = (
	'<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">'
	'<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>'
	'</container>'
)


class Case(NamedTuple):
	name: str
	file_name: str
	opf: str | None


def opf(version: str, metadata: str) -> str:
	return (
		f'<?xml version="1.0" encoding="utf-8"?>\n<package xmlns="http://www.idpf.org/2007/opf" version="{version}"'
		' unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"'
		f' xmlns:opf="http://www.idpf.org/2007/opf"><dc:identifier id="id">x</dc:identifier>{metadata}</metadata>'
		'<manifest/><spine/></package>'
	)


def opf2(metadata: str) -> str:
	return opf('2.0', metadata)


def opf3(metadata: str) -> str:
	return opf('3.0', metadata)


def book(name: str, title: str, authors: tuple[str, ...] = ('Ann Author',), language: str = 'en') -> Case:
	creators = ''.join(f'<dc:creator opf:role="aut">{author}</dc:creator>' for author in authors)
	return Case(name, f'{name}.epub', opf2(f'<dc:title>{title}</dc:title>{creators}<dc:language>{language}</dc:language>'))


def corpus() -> list[Case]:
	return [
		book('plain', 'Plain Book'),
		book('article_english_the', 'The Hobbit', ('J. R. R. Tolkien',)),
		book('article_english_a', 'A Game of Thrones', ('George R. R. Martin',)),
		book('article_english_an', 'An Instance', ('Iain Pears',)),
		book('article_english_not_a_prefix', 'Theory of Everything'),
		book('article_english_spaces', 'The   Hobbit'),
		book('article_german', 'Der Prozess', ('Franz Kafka',), 'de'),
		book('article_german_english_title', 'The Hobbit', language='de'),
		book('article_french_elided', "L'Étranger", ('Albert Camus',), 'fr'),
		book('article_french_de_la', 'De La Terre à la Lune', ('Jules Verne',), 'fr'),
		book('article_french_les', 'Les Misérables', ('Victor Hugo',), 'fra'),
		book('article_spanish', 'El Aleph', ('Jorge Luis Borges',), 'es'),
		book('article_italian_dell', "Dell'amore", language='it'),
		book('article_italian_il', 'Il Gattopardo', language='it'),
		book('article_dutch_apostrophe', "'t Hooge Nest", language='nl'),
		book('article_swedish', 'Det Sjunde Inseglet', language='sv'),
		book('article_turkish', 'Bir Gün', language='tr'),
		book('article_afrikaans', 'Die Kind', language='af'),
		book('article_greek', 'O Kapetan', language='el'),
		book('article_hungarian', 'Az Ember', language='hu'),
		book('article_esperanto', 'La Mastro', language='eo'),
		book('article_portuguese', 'Os Lusíadas', language='pt'),
		book('article_romanian', 'Un Om', language='ro'),
		book('article_polish_none', 'A Czas', language='pl'),
		book('article_case_insensitive', 'THE HOBBIT'),
		book('language_tag_region', 'The Hobbit', language='en-US'),
		book('language_name', 'Der Prozess', language='German'),
		book('language_bibliographic_code', 'Der Prozess', language='ger'),
		book('language_three_letter', 'Der Prozess', language='deu'),
		book('language_unknown_english_title', 'The Hobbit', language='xx'),
		book('language_undetermined', 'The Hobbit', language='und'),
		Case('language_none', 'language_none.epub', opf2('<dc:title>The Hobbit</dc:title><dc:creator>Ann Author</dc:creator>')),
		Case(
			'language_first_invalid',
			'language_first_invalid.epub',
			opf2('<dc:title>Der Prozess</dc:title><dc:language>xx</dc:language><dc:language>de</dc:language>'),
		),
		Case(
			'language_und_first_opf2',
			'language_und_first_opf2.epub',
			opf2('<dc:title>Der Prozess</dc:title><dc:language>und</dc:language><dc:language>de</dc:language>'),
		),
		Case(
			'language_und_first_opf3',
			'language_und_first_opf3.epub',
			opf3('<dc:title>Der Prozess</dc:title><dc:language>und</dc:language><dc:language>de</dc:language>'),
		),
		book('quotes_curly', '“The Hobbit”'),
		book('quotes_straight', '"The Hobbit"'),
		book('quotes_single', "'The Hobbit'"),
		book('quotes_guillemets', '«Le Petit Prince»', language='fr'),
		Case(
			'title_sort_meta',
			'title_sort_meta.epub',
			opf2('<dc:title>The Hobbit</dc:title><meta name="calibre:title_sort" content="Hobbit Sorted"/><dc:language>en</dc:language>'),
		),
		Case(
			'title_sort_file_as_attribute',
			'title_sort_file_as_attribute.epub',
			opf2('<dc:title opf:file-as="Sorted Title">The Hobbit</dc:title>'),
		),
		Case(
			'title_sort_refines',
			'title_sort_refines.epub',
			opf3('<dc:title id="t">The Hobbit</dc:title><meta refines="#t" property="file-as">Refined Sort</meta>'),
		),
		Case(
			'title_main_and_subtitle',
			'title_main_and_subtitle.epub',
			opf3(
				'<dc:title id="s">There and Back Again</dc:title><meta refines="#s" property="title-type">subtitle</meta>'
				'<dc:title id="m">The Hobbit</dc:title><meta refines="#m" property="title-type">main</meta>'
			),
		),
		Case('title_first_of_two_opf2', 'title_first_of_two_opf2.epub', opf2('<dc:title>First</dc:title><dc:title>Second</dc:title>')),
		Case('title_blank_then_real', 'title_blank_then_real.epub', opf2('<dc:title>  </dc:title><dc:title>Real Title</dc:title>')),
		book('title_whitespace_runs', 'A\tTitle\n  With   Runs'),
		book('title_nbsp', 'A  Title'),
		book('authors_two_creators', 'Two', ('Jane Doe', 'John Smith')),
		book('authors_ampersand', 'Amp', ('Jane Doe &amp; John Smith',)),
		book('authors_and', 'And', ('Jane Doe and John Smith',)),
		book('authors_with', 'With', ('Jane Doe with John Smith',)),
		book('authors_double_ampersand', 'Dbl', ('Simon &amp;&amp; Schuster',)),
		book('authors_comma', 'Comma', ('Doe, Jane',)),
		book('authors_suffix', 'Suffix', ('John Smith Jr.',)),
		book('authors_prefix', 'Prefix', ('Dr. John Smith',)),
		book('authors_copyword', 'Copy', ('Acme Software',)),
		book('authors_single_token', 'Symposium', ('Plato',)),
		book('authors_brackets', 'Brackets', ('John (Jack) Smith',)),
		book('authors_surname_prefix', 'Fables', ('Jean de La Fontaine',)),
		book('authors_duplicate', 'Dup', ('Jane Doe', 'Jane Doe')),
		book('authors_many', 'Many', tuple(f'Author Number{index} Long-Surname' for index in range(10))),
		Case(
			'author_sort_file_as_opf2',
			'author_sort_file_as_opf2.epub',
			opf2('<dc:title>T</dc:title><dc:creator opf:role="aut" opf:file-as="Zed, Q">Jane Doe</dc:creator>'),
		),
		Case(
			'author_sort_mixed_opf2',
			'author_sort_mixed_opf2.epub',
			opf2(
				'<dc:title>T</dc:title><dc:creator opf:role="aut">John Smith</dc:creator>'
				'<dc:creator opf:role="aut" opf:file-as="Zed, Q">Jane Doe</dc:creator>'
			),
		),
		Case(
			'author_sort_two_file_as_opf2',
			'author_sort_two_file_as_opf2.epub',
			opf2(
				'<dc:title>T</dc:title><dc:creator opf:role="aut" opf:file-as="One, A">A One</dc:creator>'
				'<dc:creator opf:role="aut" opf:file-as="Two, B">B Two</dc:creator>'
			),
		),
		Case(
			'author_sort_mixed_opf3',
			'author_sort_mixed_opf3.epub',
			opf3(
				'<dc:title>T</dc:title><dc:creator id="a">Jane Doe</dc:creator><meta refines="#a" property="file-as">Zed, Q</meta>'
				'<dc:creator id="b">John Smith</dc:creator>'
			),
		),
		Case(
			'author_sort_two_file_as_opf3',
			'author_sort_two_file_as_opf3.epub',
			opf3(
				'<dc:title>T</dc:title><dc:creator id="a">A One</dc:creator><meta refines="#a" property="file-as">One, A</meta>'
				'<dc:creator id="b">B Two</dc:creator><meta refines="#b" property="file-as">Two, B</meta>'
			),
		),
		Case(
			'authors_roles_opf2',
			'authors_roles_opf2.epub',
			opf2(
				'<dc:title>T</dc:title><dc:creator opf:role="ill">Ill Ustrator</dc:creator>'
				'<dc:creator opf:role="aut">Real Author</dc:creator><dc:creator>No Role</dc:creator>'
			),
		),
		Case(
			'authors_editor_only_opf2',
			'authors_editor_only_opf2.epub',
			opf2('<dc:title>T</dc:title><dc:creator opf:role="edt">Ed Itor</dc:creator>'),
		),
		Case(
			'authors_roles_opf3',
			'authors_roles_opf3.epub',
			opf3(
				'<dc:title>T</dc:title><dc:creator id="i">Ill Ustrator</dc:creator><meta refines="#i" property="role" scheme="marc:relators">ill</meta>'
				'<dc:creator id="a">Real Author</dc:creator><meta refines="#a" property="role" scheme="marc:relators">aut</meta>'
				'<dc:creator>No Role</dc:creator>'
			),
		),
		Case(
			'authors_editor_only_opf3',
			'authors_editor_only_opf3.epub',
			opf3('<dc:title>T</dc:title><dc:creator id="e">Ed Itor</dc:creator><meta refines="#e" property="role" scheme="marc:relators">edt</meta>'),
		),
		Case(
			'authors_display_seq_opf3',
			'authors_display_seq_opf3.epub',
			opf3(
				'<dc:title>T</dc:title><dc:creator id="a">Second Author</dc:creator><meta refines="#a" property="display-seq">2</meta>'
				'<dc:creator id="b">First Author</dc:creator><meta refines="#b" property="display-seq">1</meta>'
			),
		),
		Case('missing_title', 'missing_title.epub', opf2('<dc:creator>Jane Doe</dc:creator>')),
		Case('missing_authors', 'missing_authors.epub', opf2('<dc:title>Lonely</dc:title>')),
		Case('missing_both_opf2', 'missing_both_opf2.epub', opf2('')),
		Case('missing_both_opf3', 'missing_both_opf3.epub', opf3('')),
		Case('filename_pattern', 'Pattern Title - Pattern Author.epub', opf2('')),
		Case('filename_pattern_underscores', 'Under_Score_Title - Some_Body.epub', opf2('')),
		Case('filename_pattern_two_dashes', 'A - B - C.epub', opf2('')),
		Case('filename_pattern_overlapping_separators', 'Title - - Author.epub', opf2('')),
		Case('filename_no_pattern', 'no pattern here.epub', opf2('')),
		Case('filename_author_fills_missing_author', 'Ignored Title - File Author.epub', opf2('<dc:title>Kept Title</dc:title>')),
		Case('filename_not_a_zip', 'Broken Title - Broken Author.epub', None),
		Case('filename_not_a_zip_no_pattern', 'just_a_broken_book.epub', None),
		book('unicode_latin', 'Ångström Œuvre Façade Straße', ('Zoë Ñúñez',)),
		book('unicode_greek', 'Οδύσσεια', ('Όμηρος',)),
		book('unicode_cyrillic', 'Война и мир', ('Лев Толстой',)),
		book('unicode_cjk', '测试书名', ('李小龙',)),
		book('unicode_kana', 'こころ', ('夏目漱石',)),
		book('unicode_hangul', '채식주의자', ('한강',)),
		book('unicode_arabic', 'ألف ليلة وليلة', ('مجهول',)),
		book('unicode_hebrew', 'מכתבים', ('ש"י עגנון',)),
		book('unicode_emoji', 'Smile 😀 Book 📚', ('Emo Ji',)),
		book('unicode_combining', 'Café Amélie', ('Rémy',)),
		book('unicode_fullwidth_ligature', 'Ｆｕｌｌ ﬁne ﬂow', ('Ｗｉｄｅ',)),
		book('punctuation_reserved_characters', 'a\\b|c?d*e&lt;f"g:h&gt;i+j', ('Pun Ctuation',)),
		book('punctuation_slashes', 'AC/DC and Back\\Slash', ('Slash/Er',)),
		book('reserved_name_title', 'CON', ('nul',)),
		book('reserved_name_author', 'aux', ('Com1',)),
		book('leading_dot_title', '.hidden', ('Ann Author',)),
		book('leading_dots_parent', '../../etc/passwd', ('../root',)),
		book('only_dots', '...', ('..',)),
		book('trailing_dot', 'Etc...', ('Mr.',)),
		book('control_delete', 'Del&#x7f;ete', ('Ann Author',)),
		book('control_next_line', 'Next&#x85;Line', ('Ann Author',)),
		book('bidi_override', 'Left‮Right', ('Ann Author',)),
		book('long_title', ' '.join(['Supercalifragilistic'] * 15), ('Short Author',)),
		book('long_author', 'Short', (' '.join(['Longauthorname'] * 15),)),
		book('long_both', ' '.join(['Title'] * 40), tuple(' '.join(['Name'] * 10) for _ in range(5))),
		book('long_cjk_title', '长' * 120, ('作者',)),
		book('long_single_word', 'x' * 400, ('y' * 300,)),
		Case(
			'series',
			'series.epub',
			opf2(
				'<dc:title>A Clash of Kings</dc:title><dc:creator>George R. R. Martin</dc:creator>'
				'<meta name="calibre:series" content="A Song of Ice and Fire"/><meta name="calibre:series_index" content="2"/>'
			),
		),
		*series_corpus(),
	]


def series_case(name: str, write: Callable[[str], str], metadata: str) -> Case:
	return Case(name, f'{name}.epub', write(f'<dc:title>{name}</dc:title><dc:creator>Ann Author</dc:creator>{metadata}'))


def calibre_series(series: str, index: str | None = None) -> str:
	return f'<meta name="calibre:series" content="{series}"/>' + (
		'' if index is None else f'<meta name="calibre:series_index" content="{index}"/>'
	)


def collection(series: str, *refines: tuple[str, str], identifier: str | None = 'c1') -> str:
	return (
		'<meta property="belongs-to-collection"'
		+ ('' if identifier is None else f' id="{identifier}"')
		+ f'>{series}</meta>'
		+ ''.join(f'<meta refines="#{identifier}" property="{prop}">{value}</meta>' for prop, value in refines)
	)


def series_corpus() -> list[Case]:
	return [
		series_case('series_opf2_no_index', opf2, calibre_series('Indexless Saga')),
		series_case('series_opf2_decimal_index', opf2, calibre_series('Decimal Saga', '2.50')),
		series_case('series_opf2_exponent_index', opf2, calibre_series('Exponent Saga', '1e3')),
		series_case('series_opf2_negative_index', opf2, calibre_series('Negative Saga', '-2')),
		series_case('series_opf2_underscore_index', opf2, calibre_series('Underscore Saga', '1_0')),
		series_case('series_opf2_arabic_indic_index', opf2, calibre_series('Arabic Indic Saga', '\u0662')),
		series_case('series_opf2_garbage_index', opf2, calibre_series('Garbage Saga', 'abc')),
		series_case('series_opf2_padded_index', opf2, calibre_series('Padded Saga', ' 3 ')),
		series_case('series_opf2_whitespace_name', opf2, calibre_series('  Spaced \t  Saga  ', '4')),
		series_case('series_opf2_text_not_content', opf2, '<meta name="calibre:series">Text Saga</meta>'),
		series_case('series_opf2_index_only', opf2, '<meta name="calibre:series_index" content="5"/>'),
		series_case('series_opf2_empty_name', opf2, calibre_series('', '6')),
		series_case('series_opf2_upper_case_name', opf2, '<meta name="CALIBRE:SERIES" content="Shouted Saga"/>'),
		series_case('series_opf2_element', opf2, '<opf:series>Element Saga</opf:series>'),
		series_case(
			'series_opf2_last_wins', opf2, calibre_series('First Saga', '1') + calibre_series('Last Saga', '7')
		),
		series_case(
			'series_opf3_collection',
			opf3,
			collection('Collected Saga', ('collection-type', 'series'), ('group-position', '3')),
		),
		series_case('series_opf3_collection_no_position', opf3, collection('Unplaced Saga', ('collection-type', 'series'))),
		series_case(
			'series_opf3_collection_garbage_position',
			opf3,
			collection('Misplaced Saga', ('collection-type', 'series'), ('group-position', 'third')),
		),
		series_case(
			'series_opf3_collection_not_series',
			opf3,
			collection('Set Saga', ('collection-type', 'set'), ('group-position', '2'))
			+ calibre_series('Fallback Saga', '8'),
		),
		series_case(
			'series_opf3_collection_over_legacy',
			opf3,
			collection('Preferred Saga', ('collection-type', 'series'), ('group-position', '9'))
			+ calibre_series('Ignored Saga', '1'),
		),
		series_case(
			'series_opf3_collection_without_id',
			opf3,
			collection('Anonymous Saga', identifier=None) + calibre_series('Identified Saga', '2'),
		),
		series_case('series_opf3_legacy', opf3, calibre_series('Legacy Saga', '11')),
		series_case(
			'series_opf3_legacy_first_readable_index',
			opf3,
			'<meta name="calibre:series_index" content="x"/><meta name="calibre:series_index" content="12"/>'
			+ calibre_series('Readable Saga'),
		),
		series_case(
			'series_opf3_legacy_first_named',
			opf3,
			calibre_series('   ') + calibre_series('Second Saga', '13'),
		),
	]


def epub(case: Case) -> bytes:
	path = Path(tempfile.mkdtemp()) / 'book.epub'
	if case.opf is None:
		path.write_bytes(b'this is not a zip archive')
		return path.read_bytes()
	with zipfile.ZipFile(path, 'w') as archive:
		archive.writestr(zipfile.ZipInfo('mimetype'), 'application/epub+zip')
		archive.writestr('META-INF/container.xml', CONTAINER, zipfile.ZIP_DEFLATED)
		archive.writestr('content.opf', case.opf, zipfile.ZIP_DEFLATED)
	return path.read_bytes()


def add(library: Path, path: Path) -> int:
	output = subprocess.run(
		['calibredb', '--with-library', str(library), 'add', '--duplicates', str(path)],
		capture_output=True,
		text=True,
		check=True,
	).stdout
	match = re.search(r'Added book ids: (\d+)', output)
	if match is None:
		raise SystemExit(f'calibredb did not add {path}: {output}')
	return int(match.group(1))


def driver() -> SMART_DEVICE_APP:
	device = SMART_DEVICE_APP(None)
	device.save_template = lambda: TEMPLATE
	device.exts_path_lengths = {'epub': EXTENSION_PATH_LENGTH}
	device.client_wants_uuid_file_names = False
	device.device_book_cache = {}
	device.known_metadata = {}
	return device


def main(out: Path) -> None:
	work = Path(tempfile.mkdtemp())
	library = work / 'library'
	library.mkdir()
	cases = corpus()
	ids = []
	for case in cases:
		path = work / case.name / case.file_name
		path.parent.mkdir()
		path.write_bytes(epub(case))
		ids.append(add(library, path))
	cache = db(str(library)).new_api
	device = driver()
	out.mkdir(parents=True, exist_ok=True)
	for stale in out.glob('*.json'):
		stale.unlink()
	for case, book_id in zip(cases, ids, strict=True):
		mi = cache.get_metadata(book_id)
		mi.application_id = ''
		fixture = {
			'file_name': case.file_name,
			'opf': case.opf,
			'library': {
				'title': mi.title,
				'title_sort': mi.title_sort,
				'authors': list(mi.authors),
				'author_sort': mi.author_sort,
				'languages': list(mi.languages),
				'series': {'name': mi.series, 'index': mi.series_index} if mi.series else None,
			},
			'lpath': device._create_upload_path(mi, 'book.epub'),
		}
		(out / f'{case.name}.json').write_text(json.dumps(fixture, ensure_ascii=False, indent='\t') + '\n', encoding='utf-8')


main(Path(sys.argv[-1]))
