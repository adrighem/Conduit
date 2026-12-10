desktop_conf = configuration_data()
desktop_conf.set('bindir', get_option('prefix') / get_option('bindir'))
desktop_in = configure_file(
  input: 'eu.vanadrighem.conduit.desktop.in',
  output: 'eu.vanadrighem.conduit.desktop.in.configured',
  configuration: desktop_conf
)

desktop_file = i18n.merge_file(
        input: desktop_in,
       output: 'eu.vanadrighem.conduit.desktop',
         type: 'desktop',
       po_dir: '../po',
      install: true,
  install_dir: get_option('datadir') / 'applications'
)

desktop_utils = find_program('desktop-file-validate', required: false)
if desktop_utils.found()
  test('Validate desktop file', desktop_utils, args: [desktop_file])
endif

# Release Please keeps one <release> entry in the template; the build fills in
# the full release history from the changelog.
appstream_in = custom_target(
  'metainfo-release-history',
    input: [
      'eu.vanadrighem.conduit.metainfo.xml.in',
      '../CHANGELOG.md',
      'metainfo_releases.py',
    ],
   output: 'eu.vanadrighem.conduit.metainfo.xml.in',
  command: [find_program('python3'), '@INPUT2@', '@INPUT0@', '@INPUT1@', '@OUTPUT@'],
)

appstream_file = i18n.merge_file(
        input: appstream_in,
       output: 'eu.vanadrighem.conduit.metainfo.xml',
       po_dir: '../po',
      install: true,
  install_dir: get_option('datadir') / 'metainfo'
)

appstreamcli = find_program('appstreamcli', required: false, disabler: true)
test('Validate appstream file', appstreamcli,
     args: ['validate', '--no-net', '--explain', appstream_file])

install_data('eu.vanadrighem.conduit.gschema.xml',
  install_dir: get_option('datadir') / 'glib-2.0' / 'schemas'
)

install_data('eu.vanadrighem.conduit.search-provider.ini',
  install_dir: get_option('datadir') / 'gnome-shell' / 'search-providers'
)

compile_schemas = find_program('glib-compile-schemas', required: false, disabler: true)
test('Validate schema file',
     compile_schemas,
     args: ['--strict', '--dry-run', meson.current_source_dir()])


service_conf = configuration_data()
service_conf.set('bindir', get_option('prefix') / get_option('bindir'))
configure_file(
  input: 'eu.vanadrighem.conduit.service.in',
  output: 'eu.vanadrighem.conduit.service',
  configuration: service_conf,
  install_dir: get_option('datadir') / 'dbus-1' / 'services'
)

subdir('icons')
