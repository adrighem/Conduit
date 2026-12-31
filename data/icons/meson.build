application_id = 'eu.vanadrighem.conduit'

app_icon_sizes = [
  '16x16',
  '24x24',
  '32x32',
  '48x48',
  '64x64',
  '128x128',
  '256x256',
  '512x512',
]

foreach icon_size : app_icon_sizes
  icon_dir = 'hicolor' / icon_size / 'apps'
  install_data(
    icon_dir / ('@0@.png').format(application_id),
    install_dir: get_option('datadir') / 'icons' / icon_dir
  )
endforeach

# Meson upgrades do not remove files deleted from a later install manifest.
# Run this before gnome.post_install() rebuilds the hicolor icon cache.
branding_cleanup_python = import('python').find_installation('python3')
meson.add_install_script(
  branding_cleanup_python,
  files('cleanup-legacy-branding.py'),
  get_option('datadir'),
)

# The panel needs a theme-colored silhouette at small sizes.
tray_icon_dir = 'hicolor' / 'scalable' / 'apps'
install_data(
  tray_icon_dir / ('@0@-tray-symbolic.svg').format(application_id),
  install_dir: get_option('datadir') / 'icons' / tray_icon_dir
)
