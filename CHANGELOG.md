# Changelog

## [0.11.0](https://github.com/adrighem/Conduit/compare/v0.10.0...v0.11.0) (2027-01-02)


### Features

* **canvas:** add canvas renderer and conversation view stack ([8c89c98](https://github.com/adrighem/Conduit/commit/8c89c982a8c4530c21e9d16e74124d35e7664ca7))
* **canvas:** add canvas tab model and Quip HTML converter ([976d72e](https://github.com/adrighem/Conduit/commit/976d72ead268fef3f2bd8cbefe0643b3086633d4))
* **canvas:** load canvases through the runtime ([21ec408](https://github.com/adrighem/Conduit/commit/21ec40836a168ccc6e117305fd14f0f84b57e0fc))
* **canvas:** name tabs after canvas titles and keep canvases fresh ([3ccc16f](https://github.com/adrighem/Conduit/commit/3ccc16f1693544b6bbb2a0f75eed7149c2be28c0))
* **canvas:** show canvases as conversation tabs ([9ee318b](https://github.com/adrighem/Conduit/commit/9ee318bfff389f7308c92b88185616c5f999dbcc))
* **composer:** run any slash command, leading space posts it as text ([#133](https://github.com/adrighem/Conduit/issues/133)) ([f76ddb6](https://github.com/adrighem/Conduit/commit/f76ddb6bda5a1886a7201d1d15ba1333468ad679))
* **conductor:** add canvas pane track and implementation plan ([affd06f](https://github.com/adrighem/Conduit/commit/affd06f3c690ef8b33f0e901cd2c55f3594f372f))
* **messages:** delete your own messages from the message menu ([099ca20](https://github.com/adrighem/Conduit/commit/099ca20a0ca1db95571be7d70331f0f82a0c9246))
* **messages:** edit your own messages from the message menu ([3c256df](https://github.com/adrighem/Conduit/commit/3c256df387beca5482ef90863728b0366a33d0bd))
* **store:** support opt-in SQLCipher history with a Secret Service key ([#64](https://github.com/adrighem/Conduit/issues/64)) ([e6f2a1e](https://github.com/adrighem/Conduit/commit/e6f2a1ec46d09a63739acec748fcfbfb66cdee32)), closes [#58](https://github.com/adrighem/Conduit/issues/58) [#121](https://github.com/adrighem/Conduit/issues/121)
* **viewer:** pop out the media viewer and open saved media ([6993157](https://github.com/adrighem/Conduit/commit/6993157a4989f52d0e90f958e5836ec391623934))


### Bug Fixes

* **auth:** add missing team:read user scope for workspace info (refs [#65](https://github.com/adrighem/Conduit/issues/65)) ([1ce663b](https://github.com/adrighem/Conduit/commit/1ce663b773993d7ddedd71972af36b0cf35b3b2d))
* **auth:** remove bot-only channels:join from user OAuth scopes ([#65](https://github.com/adrighem/Conduit/issues/65)) ([1bc5409](https://github.com/adrighem/Conduit/commit/1bc540918841d0a1832792fe6c31a2fafc0f2ae6)), closes [#59](https://github.com/adrighem/Conduit/issues/59)
* **canvas:** harden canvas loading and conversion ([b433c04](https://github.com/adrighem/Conduit/commit/b433c048a2e66d0d2aa81eab0cf91b017e918e3f))
* **canvas:** polish canvas tab window behaviour ([f05b47c](https://github.com/adrighem/Conduit/commit/f05b47c6eb29ec1ec029841cc19d48737d8461be))
* **composer:** offer installed apps in @ completion and the people picker ([#83](https://github.com/adrighem/Conduit/issues/83)) ([1d8786c](https://github.com/adrighem/Conduit/commit/1d8786c05c61a78eb28281d9a67a6e389990313d))
* **composer:** target the thread root on reply and send stray typing to the composer ([#107](https://github.com/adrighem/Conduit/issues/107)) ([b872230](https://github.com/adrighem/Conduit/commit/b87223006b144dce8e455f4d87cd76f93e4ad3da)), closes [#106](https://github.com/adrighem/Conduit/issues/106)
* **deps:** bump rusqlite to 0.44 for SQLite 3.55.0 (refs [#58](https://github.com/adrighem/Conduit/issues/58)) ([#70](https://github.com/adrighem/Conduit/issues/70)) ([395bdea](https://github.com/adrighem/Conduit/commit/395bdea9fc5ca64916796c8d432c86e9e551774a))
* **images:** honor EXIF rotation and decode inline images at display size ([290648c](https://github.com/adrighem/Conduit/commit/290648c2e90cc72fe3c0f7542a6140407f6a92c5))
* **preferences:** ask before closing with an unsaved app token ([#130](https://github.com/adrighem/Conduit/issues/130)) ([6c688f2](https://github.com/adrighem/Conduit/commit/6c688f295688a64ec7cde38b38256b8a1e83290a))
* **slack:** keep Slack's error code when an answer lacks its payload ([6570b91](https://github.com/adrighem/Conduit/commit/6570b914ba3f1646c5bddc93a56b44ed00f9bd20))
* **sync:** remove messages deleted while realtime was disconnected ([099ca20](https://github.com/adrighem/Conduit/commit/099ca20a0ca1db95571be7d70331f0f82a0c9246))
* **timeline:** keep the hover bar off message text ([#129](https://github.com/adrighem/Conduit/issues/129)) ([baf225f](https://github.com/adrighem/Conduit/commit/baf225fe330256d700d39e236544aac66f1665c6)), closes [#76](https://github.com/adrighem/Conduit/issues/76)
* **timeline:** mark quotes from conversations you cannot open ([da1468e](https://github.com/adrighem/Conduit/commit/da1468ed1e6fbe5ab1c43634c369dfb1f8588269))
* **timeline:** show Slack app profile images and names on bot messages ([#99](https://github.com/adrighem/Conduit/issues/99)) ([887a11a](https://github.com/adrighem/Conduit/commit/887a11ab9be5dc5ccb41fd8b312438e65ee48f24)), closes [#98](https://github.com/adrighem/Conduit/issues/98) [#126](https://github.com/adrighem/Conduit/issues/126)
* **viewer:** keep the aspect ratio when zooming and zoom past the pane size ([6993157](https://github.com/adrighem/Conduit/commit/6993157a4989f52d0e90f958e5836ec391623934))
* **window:** keep window controls visible with the thread pane open ([#128](https://github.com/adrighem/Conduit/issues/128)) ([fc4be1e](https://github.com/adrighem/Conduit/commit/fc4be1e68c48b4b91864ad3cf28661cc966cbaec)), closes [#81](https://github.com/adrighem/Conduit/issues/81) [#127](https://github.com/adrighem/Conduit/issues/127)


### Performance Improvements

* **memory:** return freed heap to the system and add --low-memory ([4f512de](https://github.com/adrighem/Conduit/commit/4f512de696f8faa5bac3dfc8c9644b26e94ac2f2))
* **memory:** share and slim cached workspace payloads ([46ea33b](https://github.com/adrighem/Conduit/commit/46ea33bac44a15a7fbf5e5306569855b382fc454))
* **threads:** update one record on thread read ([5833c87](https://github.com/adrighem/Conduit/commit/5833c87b613f52834c922c5aa2909c3eacb08ebb))
* **timeline:** reclaim idle caches and add an opt-in low-memory mode ([#68](https://github.com/adrighem/Conduit/issues/68)) ([cbc606f](https://github.com/adrighem/Conduit/commit/cbc606f90bd70b88cc06fda49aff9ca4391bd408)), closes [#62](https://github.com/adrighem/Conduit/issues/62)

## [0.10.0](https://github.com/adrighem/Conduit/compare/v0.9.0...v0.10.0) (2026-12-10)


### Features

* **composer:** add "Also send to channel" for thread replies ([5bb0f57](https://github.com/adrighem/Conduit/commit/5bb0f57cb2ad36135708f0edde44a71e0fa41c0c))
* new screenshot to show off the updated window ([b69e4c2](https://github.com/adrighem/Conduit/commit/b69e4c23c1b8f97491df3f4475acd8c812013bbf))
* **packaging:** prepare metainfo and manifest for Flathub submission ([0bdc2e2](https://github.com/adrighem/Conduit/commit/0bdc2e26f8f325e24e1025313d52bf60a5f312d2))
* **sidebar:** list direct messages before channels in unread filter ([1d9501c](https://github.com/adrighem/Conduit/commit/1d9501c262d8edf7e4a35c5c083a9c7edadb7bd4))
* **timeline:** show author status emoji in message headers ([f6f042a](https://github.com/adrighem/Conduit/commit/f6f042a500559f58a227c0293da2a1a24e57967c))
* **timeline:** show files of forwarded and shared messages (fixes [#47](https://github.com/adrighem/Conduit/issues/47)) ([615980a](https://github.com/adrighem/Conduit/commit/615980a90c246d2219222860ce938469b27869e8))
* **timeline:** show reply user mini avatars in thread pill ([5ade35f](https://github.com/adrighem/Conduit/commit/5ade35f82972ecaf16b55db4b45970b8a6075eff))
* **timeline:** show unicode emoji in button labels ([395154e](https://github.com/adrighem/Conduit/commit/395154ec64181bda896e35680cc87664ddacbea4))


### Bug Fixes

* **notifications:** keep full link URL when Slack link label is ellipsed ([ba6bbe2](https://github.com/adrighem/Conduit/commit/ba6bbe226bc7ff0729f902f6b51702a5d8739324))
* **packaging:** keep the full AppStream release history ([45726b5](https://github.com/adrighem/Conduit/commit/45726b59b5bd8f68e0cd4786198b92d2263717ff))
* **picker:** fix arrow navigation between search entry and results ([28b88c7](https://github.com/adrighem/Conduit/commit/28b88c7d7f5c6fc0e45275c393716fa8a01c22c2))
* **timeline:** anchor label mention popovers at clicked link ([b6a7525](https://github.com/adrighem/Conduit/commit/b6a7525ae4c4678e191bca118b0f34297a3d3819))
* **timeline:** harden quick bar hover and overflow popover lifecycle ([42ef989](https://github.com/adrighem/Conduit/commit/42ef9894650854d863fbb6bb09cda2e9cbe3fe32))
* **timeline:** render Block Kit table blocks ([5a1959c](https://github.com/adrighem/Conduit/commit/5a1959c191c7b9fb723414c7a99333dbe021c8ea))


### Performance Improvements

* keep the GTK main thread responsive ([#46](https://github.com/adrighem/Conduit/issues/46)) ([c5751ac](https://github.com/adrighem/Conduit/commit/c5751acadae7e418c064342e3f08690c21e151e1))
* **sidebar:** build sidebar row widgets once in setup and update in bind (fixes [#49](https://github.com/adrighem/Conduit/issues/49)) ([4a36f30](https://github.com/adrighem/Conduit/commit/4a36f30804f393f27a00d95eb40e01c70c3d3238))
* **timeline:** reuse timeline row widgets across binds (fixes [#48](https://github.com/adrighem/Conduit/issues/48)) ([f733e52](https://github.com/adrighem/Conduit/commit/f733e52c3e3979706afa55938b5d8adfaf14e7e5))
* **timeline:** share messages with timeline rows instead of cloning (fixes [#50](https://github.com/adrighem/Conduit/issues/50)) ([629292a](https://github.com/adrighem/Conduit/commit/629292adc1530488a26e8f9e59a6cb7bf657588e))
* **workspace:** merge queued workspace patches per frame (fixes [#51](https://github.com/adrighem/Conduit/issues/51)) ([4e70538](https://github.com/adrighem/Conduit/commit/4e7053892f6f186cd3e1a4dc5f4104ad8194d233))

## [0.9.0](https://github.com/adrighem/Conduit/compare/v0.8.0...v0.9.0) (2026-11-08)


### Features

* **activity:** mentions, reactions and threads feed with unread filter ([69c3bb2](https://github.com/adrighem/Conduit/commit/69c3bb29a77478b01f13782c3147fa207aafcd1a))
* **channels:** group DM conversion, titlebar private lock, and sidebar menu color fix ([d57744d](https://github.com/adrighem/Conduit/commit/d57744d5bcb70045e5d4a467aababa49eb324ef7))
* **navigation:** forward history and back history menu ([3f35642](https://github.com/adrighem/Conduit/commit/3f3564260ad402e5e41cc389be6e4a2a35322b05))
* **search:** filter row, local people and channel search, sender avatars ([f17bcb1](https://github.com/adrighem/Conduit/commit/f17bcb19ce607c1a4d0f4a2b6b225125661d1b57))
* **sidebar:** list group DMs only while recent ([9e23c9f](https://github.com/adrighem/Conduit/commit/9e23c9f3834447d65e467a8e7e0fd337e34733fd))
* **sidebar:** list group DMs with a starred member in Priority ([450dba6](https://github.com/adrighem/Conduit/commit/450dba60eaa6d7936a7ae6814466633430875e70))
* **timeline:** channel mentions open a Message/Details menu ([096a725](https://github.com/adrighem/Conduit/commit/096a725b4a6359427cb82fac7ddc023d17c4e694))
* **timeline:** link broadcast replies to their thread ([ab8f78a](https://github.com/adrighem/Conduit/commit/ab8f78a252c168092fa0c612f146b4bda55bfb15))
* **timeline:** mark message unread from overflow menu, hold auto-read until switch ([7451323](https://github.com/adrighem/Conduit/commit/7451323dd3fee77555fef4bcc30963d05a86b46b))


### Bug Fixes

* **activity:** keep conversation and thread pane when returning to Messages ([f0f652a](https://github.com/adrighem/Conduit/commit/f0f652a852787f83f12ea1bdd3547875c73c6a64))
* **composer:** check the decode budget before previewing attachments ([874ffc5](https://github.com/adrighem/Conduit/commit/874ffc5aced445765faf8bd821a0ecda2a01704f))
* **deps:** bump rustls to 0.23.46 ([49a3243](https://github.com/adrighem/Conduit/commit/49a3243fd5a7b7481ea1f04bbbd71466b6f0b893))
* **emoji:** complete name prefixes before word matches ([04a050d](https://github.com/adrighem/Conduit/commit/04a050d4c5f8a3c42c6507d0af718244f0cc73c8))
* **emoji:** resolve Slack names via emoji-datasource table ([f26a014](https://github.com/adrighem/Conduit/commit/f26a0145835bf474613c439ebdb02f0d20679752))
* **markup:** keep bold, italic and code spans on one line ([22bfa3c](https://github.com/adrighem/Conduit/commit/22bfa3c4d886f2125e1c053be42e9da8d53763b0))
* **members:** match off-thread avatars to rows by user id ([b13832a](https://github.com/adrighem/Conduit/commit/b13832ade9a3e027c11957899f33c994384fd733))
* **profile:** flatten rich text fields, load avatars, align filters ([38cb9b5](https://github.com/adrighem/Conduit/commit/38cb9b5b2080979d328244e46262d5f8a93aa709))
* **reactions:** 20px quick bar emoji, size unicode glyphs like custom emoji ([3e68cd9](https://github.com/adrighem/Conduit/commit/3e68cd9e6ca549226cf69a74901ba12a85a14af8))
* **search:** keep hits the local scorer cannot confirm ([80a943c](https://github.com/adrighem/Conduit/commit/80a943c41921049babfa5d76f86b299e02fcf836))
* **threads:** clear thread unreads Slack's client.counts reports as read ([6e1ce48](https://github.com/adrighem/Conduit/commit/6e1ce48908e5e0091726bfc76776bf199a69f1ab))
* **threads:** sync thread read state from Slack across clients ([4501d9f](https://github.com/adrighem/Conduit/commit/4501d9fa010a5a95e321c86d8bde0a5595668907))
* **timeline:** align quick action bar with the hovered row's top edge ([1d9397c](https://github.com/adrighem/Conduit/commit/1d9397caab2033260c628193614071cc52c231be))
* **timeline:** keep action double-dispatch guard across re-renders ([50208b9](https://github.com/adrighem/Conduit/commit/50208b9a8199d36b763f0a0260cd93ac2d581b7b))
* **timeline:** keep code block height when highlighting swaps in ([7268f45](https://github.com/adrighem/Conduit/commit/7268f4585348ae45d0008da8d45c6476baac5cfb))
* **timeline:** keep paging off until a bottom pin lands ([741062a](https://github.com/adrighem/Conduit/commit/741062aee57cec6f7c52ae4e898fb3b7f91d2a52))
* **timeline:** read recent reactions on hover, not when rows bind ([76d6940](https://github.com/adrighem/Conduit/commit/76d6940599e867b505dd829da51e7e0f09f03f39))
* **timeline:** rebind rows at local midnight ([6f468ae](https://github.com/adrighem/Conduit/commit/6f468aee6532c5d8123b59757b2789cca88bbd53))
* **timeline:** rebuild only rows whose rendering changed, keep text selection ([3935e30](https://github.com/adrighem/Conduit/commit/3935e305bfa48024fd550ff7a78d2edfba8715e1))


### Performance Improvements

* **auth:** keep keyring calls off the runtime dispatch loop ([f28144b](https://github.com/adrighem/Conduit/commit/f28144be359efcf4eee97a39f4a090b9251fba38))
* **composer:** filter mention suggestions incrementally from a cached index ([7704353](https://github.com/adrighem/Conduit/commit/7704353f7af26b0bc192987a9d643309a14e86d3))
* **composer:** key the completion indexes on data stamps instead of invalidating ([73b0ee5](https://github.com/adrighem/Conduit/commit/73b0ee5edd007f661a0160eecf0137b943b81514))
* **images:** add an off-thread texture decode scheduler ([b4474f4](https://github.com/adrighem/Conduit/commit/b4474f4c61259262108cc8b223c228cd0b8743ba))
* **images:** bound the texture cache by bytes ([e3f1f9a](https://github.com/adrighem/Conduit/commit/e3f1f9a6563cd33967eeb348b9293f8a0472b503))
* **images:** count GIF frames from headers to skip double decodes ([6d123bd](https://github.com/adrighem/Conduit/commit/6d123bdc253f5330a03d8551c35b31b22dc7754c))
* **images:** decode emoji picker, file thumbnails and attachment previews off the GTK thread ([198deb8](https://github.com/adrighem/Conduit/commit/198deb88f22d6fa6c0ea09b9c452599a27396d62))
* **images:** decode reaction emoji and avatars off the GTK thread ([2ef3bc3](https://github.com/adrighem/Conduit/commit/2ef3bc363213c7c47729e2b146c54caf17577f46))
* **images:** load animations off the GTK thread ([77897b9](https://github.com/adrighem/Conduit/commit/77897b93abe20143bb5a6e595ea0516037936cfc))
* **images:** probe image headers in-process before glycin ([4485ce9](https://github.com/adrighem/Conduit/commit/4485ce9ce3682a587be71554deb814492f872420))
* instrument timeline binds, image decodes and API fan-out ([f8959ea](https://github.com/adrighem/Conduit/commit/f8959eae3c0effe4a512c4e78fd7fc465c0247ae))
* log image decode format and backend ([4e13a15](https://github.com/adrighem/Conduit/commit/4e13a1585ed5e1c23cb2359dede867f76a1472c7))
* **picker:** diff the people picker instead of rebuilding every row ([2760581](https://github.com/adrighem/Conduit/commit/27605818445438ed6304679e17fb83e34652b241))
* **picker:** keep scroll and selection on refresh, gate people and completion ([3675129](https://github.com/adrighem/Conduit/commit/36751291b70d275381e65c0d4826f37a34b279d3))
* **picker:** virtualize the conversation picker and skip hidden rebuilds ([1873e20](https://github.com/adrighem/Conduit/commit/1873e20506324861e23426ecf0c80551fa06e49c))
* **reactions:** decode small PNG/JPEG reaction emoji in-process ([b9b6c1a](https://github.com/adrighem/Conduit/commit/b9b6c1a957ca0b6374c486c6a761f495d4c3d89f))
* **sidebar:** coalesce full sidebar renders to one per frame ([774bcab](https://github.com/adrighem/Conduit/commit/774bcab6f99f5ed2e1ac5df3a8c76168b8283e44))
* **startup:** cap history prefetch at 12 and run it 3 at a time ([4ddebd1](https://github.com/adrighem/Conduit/commit/4ddebd11b893b67621de64ac04162a483585d12a))
* **startup:** fill user names from users.list instead of users.info ([44e740e](https://github.com/adrighem/Conduit/commit/44e740e835ccf400b113f86f3f43ae6c552f6b82))
* **startup:** persist and resume channel discovery, resolve mentions on demand ([1e86dfd](https://github.com/adrighem/Conduit/commit/1e86dfd2c41f602799d7e6a3a96b742dacba1046))
* **startup:** run conversation discovery lazily instead of on every login ([27afd71](https://github.com/adrighem/Conduit/commit/27afd71d567408fe913a5c971f33bed9150fe044))
* **startup:** serve people and user groups from the store when fresh ([9f76ed3](https://github.com/adrighem/Conduit/commit/9f76ed32758f8b807d08c1058aa1154f92b3cb81))
* **startup:** start paced discovery in the background after login ([f622a32](https://github.com/adrighem/Conduit/commit/f622a32222bc4d747cf735a0227b5227d2956fc7))
* **timeline:** build author menu popovers on first open ([02ab1e8](https://github.com/adrighem/Conduit/commit/02ab1e8e2a3e3070a1e33312077ec6d2d7a93bd8))
* **timeline:** decode timeline images and inline emoji off the GTK thread ([a2f6e1f](https://github.com/adrighem/Conduit/commit/a2f6e1f600db6efd66710916f311d8890e618dbd))
* **timeline:** highlight code blocks once they are shown ([0d6f6fd](https://github.com/adrighem/Conduit/commit/0d6f6fda08babb3206d5e5db86102b43e8b95435))
* **timeline:** rebind only rows that use an arrived image ([c9c8d5c](https://github.com/adrighem/Conduit/commit/c9c8d5c77ce14d7c22ab5727713e6f14f4ae7362))
* **timeline:** stop rebinding every row on re-render ([1461f93](https://github.com/adrighem/Conduit/commit/1461f930b3d044615ddef7492ee2261d13d323ff))
* **users:** patch timelines once per user directory change ([67134f8](https://github.com/adrighem/Conduit/commit/67134f844d76cae871affb61a60a25dc5e7df496))
* **viewer:** decode full-size images off the GTK thread ([af10c92](https://github.com/adrighem/Conduit/commit/af10c92f1ad3301ab25f589da945b5602a47354f))

## [0.8.0](https://github.com/adrighem/Conduit/compare/v0.7.1...v0.8.0) (2026-10-24)

Headline: the message timeline is now a native GTK4 subsystem, replacing the webview runtime ([35658bf](https://github.com/adrighem/Conduit/commit/35658bfbaa8270de933ee716695e55f285cfb843)).


### Features

* **reactions:** rank quick reactions over the last 50 uses ([b34f96e](https://github.com/adrighem/Conduit/commit/b34f96e149ac33ffbcedde6848cba4f932641402))
* **sidebar:** make the Unread filter a switch ([3e3ac8e](https://github.com/adrighem/Conduit/commit/3e3ac8ed1936825bb39a507ea2e90fb4159163e3))
* **timeline:** diff store items on update instead of rebuilding the list ([e480008](https://github.com/adrighem/Conduit/commit/e4800083a5c3758958ab07804577acdbbb16b97b))
* **timeline:** group consecutive messages from same author without header ([6820e44](https://github.com/adrighem/Conduit/commit/6820e4482e5121b2adb77e0343e46366db7c8043))
* **timeline:** share one animated-image player per file across rows ([8e6d8b4](https://github.com/adrighem/Conduit/commit/8e6d8b4cfd156cc05cd357ae369c5ba97de43eae))

### Bug Fixes

* **cache:** stop the asset index from serving stale misses ([afac91b](https://github.com/adrighem/Conduit/commit/afac91b35edc24d3612c603fa5fed2c5c124b7a6))
* **ci:** install gtksourceview-5 dev headers for sourceview5-sys ([2913c08](https://github.com/adrighem/Conduit/commit/2913c0876444e69a242a1ff18a7be52b34b927ea))
* **composer:** complete external people, user groups and broadcasts ([2b58910](https://github.com/adrighem/Conduit/commit/2b589101be266dc55d485047c2bf24b8870eff9d))
* **composer:** list people before groups and broadcasts in @ suggestions ([43441a3](https://github.com/adrighem/Conduit/commit/43441a3df7016c2116a5d70bd04cac1a0f7f6ea2))
* **net:** stop the Slack token from being replayed to a redirect target ([8e35909](https://github.com/adrighem/Conduit/commit/8e3590927c0ab21f806dfc9e5c101d258082b34b))
* **packaging:** vendor sourceview5 crates for Flatpak, add RPM build dep ([8b68652](https://github.com/adrighem/Conduit/commit/8b686525299d314fa68a56b4291a49fdf04c6e26))
* **reactions:** size the add-reaction icon between emoji and actions ([533196e](https://github.com/adrighem/Conduit/commit/533196e2e88ab58fd942fc6fbeed6593339bcff4))
* **release:** install gtksourceview5-devel for the Fedora RPM build ([1709b97](https://github.com/adrighem/Conduit/commit/1709b9795cef9ef4e4a98dba1bbfa32c5dab608c))
* **runtime:** keep forced mark-unread from desyncing with Slack ([d675f42](https://github.com/adrighem/Conduit/commit/d675f42ed1ff9154f3278e7e031d00bef50eb251))
* **runtime:** stop forward-only guard from re-sticking the read cursor ([98744ac](https://github.com/adrighem/Conduit/commit/98744ac0ab2c7f49c547d294e14caa07874b615b))
* **timeline:** back off after a failed older-history page load ([6d99620](https://github.com/adrighem/Conduit/commit/6d9962001c4aa45ae0720db7706ece80df4b23e0))
* **timeline:** cap the row-centering retry loop ([e3eb249](https://github.com/adrighem/Conduit/commit/e3eb24958c742dac51d0096a9c713f45c55514bd))
* **timeline:** never open a Slack-provided URL as a local path ([81cd0e1](https://github.com/adrighem/Conduit/commit/81cd0e1b6b02088684c7ab0bce3189eb87dda93e))
* **timeline:** reject images that would decompress into a memory bomb ([8bf45d3](https://github.com/adrighem/Conduit/commit/8bf45d364de62fbc3afe305cb9295b8445ac0745))
* **timeline:** reject oversized images before gdk-pixbuf can abort on them ([f046755](https://github.com/adrighem/Conduit/commit/f0467552cd2ef456dbf56012f89ce4bbe9fe1a47))
* **timeline:** render user group mentions and open their members ([2886bc7](https://github.com/adrighem/Conduit/commit/2886bc79ff6f23dda2717b8cf7b02a6cc0d07a10))
* **timeline:** resolve text view from click gesture instead of capturing it ([7e32a4b](https://github.com/adrighem/Conduit/commit/7e32a4b59c4b8b4a46e22d5dab3131b368fd2c2b))
* **timeline:** restore older-history paging lost in the native rewrite ([eba20cf](https://github.com/adrighem/Conduit/commit/eba20cf9c0c8cfd34431c5250947f37e9f59ccf8))
* **timeline:** size message emoji like Slack, jumbo matches reactions ([9f8c1ab](https://github.com/adrighem/Conduit/commit/9f8c1ab6f35967621db94f00c5412ab4a165314f))
* **ui:** close remaining decode-bomb and local-path gaps for images ([d124408](https://github.com/adrighem/Conduit/commit/d124408c02842695fb80e230a5e4840f61186dee))

### Performance Improvements

* **cache:** index the asset cache instead of rescanning it per row bind ([c8340ea](https://github.com/adrighem/Conduit/commit/c8340eabcc8cb245af6c6e8de3021aa9e02a0840))
* **window:** cache conversation titles instead of rebuilding them per render ([745b113](https://github.com/adrighem/Conduit/commit/745b113c0779344db7774c0ca6e160db8fd60fdc))

## [0.7.1](https://github.com/adrighem/Conduit/compare/v0.7.0...v0.7.1) (2026-10-14)


### Bug Fixes

* **build:** allow release-mode cargo tests 30 minutes ([716b5df](https://github.com/adrighem/Conduit/commit/716b5dff684e76f9121aa9b8add469a0d57a1b50))
* harden HTTP client redirect SSRF policy, emoji cache bounds, and add huddles state tests ([ed4fb7e](https://github.com/adrighem/Conduit/commit/ed4fb7e44b08b6815b56cada497cd9023067d5db))
* **timeline:** forward quick action bar scroll events to timeline ([68c8f90](https://github.com/adrighem/Conduit/commit/68c8f90983387c19f2817340230feeaa41b4e345))

## [0.7.0](https://github.com/adrighem/Conduit/compare/v0.6.0...v0.7.0) (2026-10-14)


### Features

* **composer:** Slack-style card composer with auto height ([02e3fe5](https://github.com/adrighem/Conduit/commit/02e3fe54b95eb5dc57ce8d56a5cc107afb501e50))
* **links:** open Slack message permalinks in Conduit ([d259061](https://github.com/adrighem/Conduit/commit/d259061dac1beb5d9575073d45a3a0efa83f578c))
* **navigation:** move workspace navigation into a vertical rail ([4f42aff](https://github.com/adrighem/Conduit/commit/4f42affb904887c60be0a6c81361f9dd5f566315))
* **picker:** rank conversation picker by attention and recency ([367e083](https://github.com/adrighem/Conduit/commit/367e083e473f0cc4f871a238d07cb7171318265f))
* **sidebar:** rank drafts and attention in conversation lists ([986048b](https://github.com/adrighem/Conduit/commit/986048b33b40db14194d6680321286e03dde9db6))
* **slash:** add /giphy support ([d0c7cdc](https://github.com/adrighem/Conduit/commit/d0c7cdce2c429598760af1c9901e689cbf3598d6))
* **slash:** add /teams-calls with unique-prefix resolution ([58eb405](https://github.com/adrighem/Conduit/commit/58eb4059fe4308e5fe44ff63b9c06ab046bd46ba))
* **slash:** show usage for /giphy without search terms ([a28676a](https://github.com/adrighem/Conduit/commit/a28676acfac012b08fff83e6398996101b74dc12))
* **theme:** follow Slack's ia_theme colours ([d234a60](https://github.com/adrighem/Conduit/commit/d234a6098982f69068fbc66f1a23593ab4e054e2))
* **threads:** list Slack's followed threads in the Threads view ([cabab30](https://github.com/adrighem/Conduit/commit/cabab3019d959ad45cbdee92bf6f1388758d30ea))
* **threads:** open threads in the conversation at their root ([2d6650a](https://github.com/adrighem/Conduit/commit/2d6650af8bc9f3bdea6d7d47fc7753dd9d27d459))
* **timeline:** two-column message rows ([39bcfaa](https://github.com/adrighem/Conduit/commit/39bcfaae447960bbac920ec481740a4637e1476f))


### Bug Fixes

* **composer:** lock tools during edit submit, IME placeholder, robust height cap ([7b952f1](https://github.com/adrighem/Conduit/commit/7b952f162d3650bd86d09feaa7417194154d67e2))
* **files:** make file card download button work ([ff94fac](https://github.com/adrighem/Conduit/commit/ff94fac533501104c61690c98707aebb9af7baa6))
* **giphy:** keep ephemeral previews across history refreshes ([171dda8](https://github.com/adrighem/Conduit/commit/171dda881d6d8fa98e1cdec4079a37c51370ad65))
* **links:** keep message links in rich messages inside Conduit ([e9edd35](https://github.com/adrighem/Conduit/commit/e9edd35a2b07c28c47787634306ef04142550e8d))
* **links:** open message permalinks without relying on the workspace URL ([fd6a296](https://github.com/adrighem/Conduit/commit/fd6a2963a9736f32a8fd83f157324225f19ed9ff))
* **navigation:** harden rail badge and icon, center icon highlight ([a7f5aa6](https://github.com/adrighem/Conduit/commit/a7f5aa62c180c752cdbaa07f7588d3d2364676b1))
* **navigation:** space rail toggles and highlight icon only ([a280207](https://github.com/adrighem/Conduit/commit/a28020704fbef763bef66d50505c7f13e343e796))
* **reactions:** size custom emoji reactions correctly ([77b00ae](https://github.com/adrighem/Conduit/commit/77b00ae5dcf0256f0bd3e67329ec40d9aad59b57))
* **read-state:** classify mark errors, track in-flight marks, emit only on change ([451a473](https://github.com/adrighem/Conduit/commit/451a473049a865b1c11266f353b2389c14479911))
* **read-state:** keep dwells alive and mark only what was seen ([766da90](https://github.com/adrighem/Conduit/commit/766da9040ad1632cfc8ba8c66a3a7332aa439f7e))
* **read-state:** keep unread badges and separators in sync ([f44b220](https://github.com/adrighem/Conduit/commit/f44b220f6848526fb98056b9bff38d06cbbf27e7))
* **rich-message:** keep mrkdwn tokens in rich text plain text ([9ad1ea0](https://github.com/adrighem/Conduit/commit/9ad1ea009ab39da26c2d524e89eb82129e535d1f))
* **search:** open search results in conversation and thread ([c001fe2](https://github.com/adrighem/Conduit/commit/c001fe2682e84ac1efeadac2e5373d16a24d41a6))
* **theme:** colour the open conversation, not the hovered row ([49ca2c7](https://github.com/adrighem/Conduit/commit/49ca2c72943e001d9bfcd31fe0dedf92b4d01235))
* **thread-pane:** hide reply footer on thread root ([d663317](https://github.com/adrighem/Conduit/commit/d6633176645cf66502a31a58ecd31eda68d310d1))
* **timeline:** keep scroll position when rows update ([d7f468f](https://github.com/adrighem/Conduit/commit/d7f468f5edc3f1c16a8f446fbfa81752f74a8f8f))
* **ui:** fixed-size message avatars, full-row sidebar highlight ([4686ca6](https://github.com/adrighem/Conduit/commit/4686ca65fb631f0f36121a6e8740420dd5547ba5))


### Performance Improvements

* **emoji-picker:** virtualize emoji grid ([747a937](https://github.com/adrighem/Conduit/commit/747a9375fb6dfba1de7ac6c1feb49bd8bc324f85))

## [0.6.0](https://github.com/adrighem/Conduit/compare/v0.5.0...v0.6.0) (2026-10-08)


### Highlights since 0.3

* **Fully native.** The web view is gone: every message is real GTK, so it's fast, smooth and matches your theme.
* **Read state syncs with Slack.** Read it here and it's read everywhere.
* **Threads, Search, Files, Later.** All native, all new.
* **A composer you'll love.** Rich text, several attachments at once, slash commands, and drag to resize.
* **Emoji that work.** Custom emoji, your favourite reactions, correct skin tones.
* **Your workspace, your colors.** Your Slack theme on every window.
* **Locked down.** Signed media downloads, proxied images, no tokens in logs.

### Features

* **composer:** Guard against unsupported slash commands in submit_composer ([c2e2fbc](https://github.com/adrighem/Conduit/commit/c2e2fbc380417e87cbbd501d6e45733d165e91c8))
* **composer:** Implement slash command tokenizer and allowlist validation ([842c376](https://github.com/adrighem/Conduit/commit/842c37604ced689a0a8d457c05f1dabdd99c32e1))
* **composer:** make composer resizable with vertical drag handle ([384bd2d](https://github.com/adrighem/Conduit/commit/384bd2dc820a5c5c94f553c75b28165b224e5a7e))
* native timeline polish — quick-action bar, mentions, media, theming ([c0d1701](https://github.com/adrighem/Conduit/commit/c0d1701aba22c3ef34b8dacf8006b81b2297f23b))
* **read-state:** unread ledger, client.counts badges, plain-text notifications ([47df40a](https://github.com/adrighem/Conduit/commit/47df40a14ff3f22a7f554631cc54daa9a48d8f76))
* **runtime:** Add RuntimeCommand::ExecuteSlashCommand and dispatch handling ([afd4462](https://github.com/adrighem/Conduit/commit/afd4462193587e107f09d1e5c8c90f6dcf463b32))
* **runtime:** add thread support to read flusher queue ([fb2e444](https://github.com/adrighem/Conduit/commit/fb2e44482d58c35d9fcdfeb150087d9ab663fe98))
* **runtime:** wire read flusher supervisor and thread mark loop ([2a84124](https://github.com/adrighem/Conduit/commit/2a841249ad80243fcad81cf568b62f32bf0eeb70))
* **sidebar:** workspace theme on all windows, unread filter, read-state groundwork ([5c71525](https://github.com/adrighem/Conduit/commit/5c715254e67ed7f43a535bb881489a6ec32a33c1))
* **slack:** add subscriptions_thread_mark api method ([ab2a414](https://github.com/adrighem/Conduit/commit/ab2a4141e3309e514114165937961c79a661c079))
* **slack:** Implement chat.command endpoint with execute_slash_command ([340df30](https://github.com/adrighem/Conduit/commit/340df3082611bdfdca271aca766e103703280aa0))
* **status:** restore emoji image preview in status dialog ([9d75866](https://github.com/adrighem/Conduit/commit/9d75866952a1a2e63160f4dbbe1d93d75d42362a))
* **timeline:** use libadwaita document font for message body text ([f2946e9](https://github.com/adrighem/Conduit/commit/f2946e9f36110db19c280052eaf6c9dd2f0bd612))
* **ui:** day separators, image proxy, author menu, profile and channel details ([5c0ba3f](https://github.com/adrighem/Conduit/commit/5c0ba3f3e39a1dfdddff0fe42262d309d7bb5eaa))
* **views:** native Threads, Search, Files and Later views ([a511be9](https://github.com/adrighem/Conduit/commit/a511be92672717d7fc1729443c5d288e75346f39))
* **window:** Wire slash command execution from composer through runtime dispatch ([db7ba59](https://github.com/adrighem/Conduit/commit/db7ba592fa337550990491f047435decf6a7831a))


### Bug Fixes

* **composer:** fix scrolled window resize ordering and pointer jitter ([942a6fe](https://github.com/adrighem/Conduit/commit/942a6fe7eb9c49015781576019ca5b00238e98bf))
* **composer:** remove stray merge conflict marker ([f3a6699](https://github.com/adrighem/Conduit/commit/f3a6699ae952b1ca9b547f37b10ab3ffc4e4d656))
* **deps:** bump rustls to 0.23.45 to fix GHSA-2mjx-qc3c-rqvc (fixes [#22](https://github.com/adrighem/Conduit/issues/22)) ([7903b06](https://github.com/adrighem/Conduit/commit/7903b06fe31d19f3609ee9fb2afebf2b5f86d65a))
* **flatpak:** regenerate cargo-sources.json for bumped dependencies ([2981b5c](https://github.com/adrighem/Conduit/commit/2981b5c63d33d909cb05af6a56ea86edde26dd39))
* **l10n:** add missing sources to POTFILES.in and localize unread separator ([33ccd38](https://github.com/adrighem/Conduit/commit/33ccd3886561213f2951faa96717982991b99526))
* resolve clippy -D warnings lints ([8706ace](https://github.com/adrighem/Conduit/commit/8706acea99b681e86017776b2a5d1f59937dbcd2))
* **slack:** validate payload signature on media downloads ([2e12c41](https://github.com/adrighem/Conduit/commit/2e12c4193fc9886a394aa843dbd480d769b171ad))
* **thread-pane:** show loading placeholder on first open; update headless tests ([8610964](https://github.com/adrighem/Conduit/commit/861096413f87fe183c051522d46f1a52b211252a))
* **timeline:** apply review fixes for native timeline, thread pane and window refs [#123](https://github.com/adrighem/Conduit/issues/123) ([d78ea3c](https://github.com/adrighem/Conduit/commit/d78ea3cc9914b33276d61d8e6975edb0daf4a8eb))
* **timeline:** dispatch actions without holding handler borrow ([a9ce697](https://github.com/adrighem/Conduit/commit/a9ce697374ac76939f7968a830aabb6254f964b3))
* **timeline:** fix layout breaking scroll on optimistic message insert ([4574699](https://github.com/adrighem/Conduit/commit/45746991274c58d1e831a663b09c549e9d1fb5be))
* **timeline:** move "New" separator with live read state ([3b567f1](https://github.com/adrighem/Conduit/commit/3b567f14db6f3f1e1777303a5ca615f939ae98bc))
* **timeline:** render native messages from MessageDocument, show GIFs ([a2a61b0](https://github.com/adrighem/Conduit/commit/a2a61b0d60a446960f1ec80dcdd6516907a448bf))
* **timeline:** resolve reaction flex wrap, static CSS providers, and LRU texture cache ([c4a0bda](https://github.com/adrighem/Conduit/commit/c4a0bda23dd82fe9e552bfe3418e1c33efe284e0))
* **timeline:** wire interactive giphy actions and clear codeql logging alert ([e6fec35](https://github.com/adrighem/Conduit/commit/e6fec353758a15851f657e59b411c37b03e79a1f))


### Performance Improvements

* **channel-details:** resolve members in idle batches ([25e8202](https://github.com/adrighem/Conduit/commit/25e8202c75bbaccc30a3b67017f844710ff03173))

## [0.5.0](https://github.com/adrighem/Conduit/compare/v0.4.0...v0.5.0) (2026-09-12)


### Features

* **composer:** add keyboard shortcut to edit thread replies ([095c75d](https://github.com/adrighem/Conduit/commit/095c75d9ce1838145594d8607bfb5a889a6e0e2b))
* **composer:** convert links to clickable links when sending messages ([04b9442](https://github.com/adrighem/Conduit/commit/04b9442d0562df987ed1f6623723763ab4815181))


### Bug Fixes

* **reactions:** canonicalize emoji aliases before mutation and api dispatch ([08b5920](https://github.com/adrighem/Conduit/commit/08b59202b8ac7d776edba008dc0cb7e60d662ba1))
* **reactions:** display shortcode in reaction and quick action tooltips ([b410892](https://github.com/adrighem/Conduit/commit/b41089202c250a6d9944d53e240f6c764ca6691a))
* **services:** update test fixture URLs to HTTPS ([2eecfb4](https://github.com/adrighem/Conduit/commit/2eecfb47191a4a8c01ce617b166a83de53b85750))

## [0.4.0](https://github.com/adrighem/Conduit/compare/v0.3.0...v0.4.0) (2026-09-01)


### Features

* **assets:** serve bounded timeline cache entries ([44f1c0f](https://github.com/adrighem/Conduit/commit/44f1c0f6979eba2fe72239e9f95a912c7600becc))
* **composer:** add rich formatting toolbars ([467cc7d](https://github.com/adrighem/Conduit/commit/467cc7d045af65b432d3618f7d6dda5983bcc123))
* **composer:** model Slack rich text ([096cc88](https://github.com/adrighem/Conduit/commit/096cc888a4404d7cc82ed037e89a3e1c847ec38f))
* **composer:** persist and send rich drafts ([62a0d7a](https://github.com/adrighem/Conduit/commit/62a0d7a27fa9afd7739cf2b142d36e2ea19e12fc))
* **composer:** send staged media in one batch ([2bfa87e](https://github.com/adrighem/Conduit/commit/2bfa87e9f8e52d75974ecb07d2bd93d8000f7771))
* **composer:** stage attachment previews ([e9ed127](https://github.com/adrighem/Conduit/commit/e9ed1276e3ac4ae3c916c4ea9adfdfa903e5e397))
* **emoji:** add bounded picker bridge protocol ([d9382e8](https://github.com/adrighem/Conduit/commit/d9382e8cc2cbcd6ae14d3c9fe0e0d24ddd689bdc)), closes [#10](https://github.com/adrighem/Conduit/issues/10)
* **emoji:** materialize picker results on demand ([c115324](https://github.com/adrighem/Conduit/commit/c11532455d9b4ff64e803f5e04a4eb6d4e50c1ce)), closes [#10](https://github.com/adrighem/Conduit/issues/10)
* **messages:** edit last sent message ([c5c1d08](https://github.com/adrighem/Conduit/commit/c5c1d085fac569529c62c155b809e1e8470dd750))
* **messages:** execute Slack app callback buttons ([acfdc0c](https://github.com/adrighem/Conduit/commit/acfdc0c800d255636ff0c4e8fad7a25a53c1bfa2))
* **metrics:** add pipeline activity counters ([0e3939f](https://github.com/adrighem/Conduit/commit/0e3939f6ea348a903c26a63a44f92a000b23f313)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **navigation:** restore last conversation ([725a59c](https://github.com/adrighem/Conduit/commit/725a59c8ef31e89421738d588ddd5e74be84e847))
* **reactions:** rank four quick responses by usage ([8528d0a](https://github.com/adrighem/Conduit/commit/8528d0ada351f69bd7c99c6584710994598076c8))
* **runtime:** integrate bounded SyncJob scheduler ([e056d48](https://github.com/adrighem/Conduit/commit/e056d4804c06f00902c837a226803714d0ad4927)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **sidebar:** define keyed projection operations ([5cb5167](https://github.com/adrighem/Conduit/commit/5cb5167ad85503fbe9862a041be36a5b80a0c47c)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **sidebar:** migrate to incremental list view ([fdc127c](https://github.com/adrighem/Conduit/commit/fdc127cb8bc78d01c77af2d79af6522d5cdafe38)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **sidebar:** prioritize unread conversations ([028bc3f](https://github.com/adrighem/Conduit/commit/028bc3fc97ae77a56394ee556ea43520802d0e94))
* **slack:** post rich text blocks ([bb868ec](https://github.com/adrighem/Conduit/commit/bb868ec4c1d1657f96f3d531cfc3d29dbdb06847))
* **status:** align emoji picker layout ([47ee7eb](https://github.com/adrighem/Conduit/commit/47ee7ebe12c54258b2eca1d916311b1fc76e9284)), closes [#10](https://github.com/adrighem/Conduit/issues/10)
* **store:** execute coordinator batches atomically ([820aef1](https://github.com/adrighem/Conduit/commit/820aef1c1201ff125d1a666e2adf7d1ee2bc4ffe)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **store:** persist message deltas ([0982111](https://github.com/adrighem/Conduit/commit/0982111e6448917e1f6b37ea3babd4e0a46dfb03)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **sync:** add scheduler counters ([147f934](https://github.com/adrighem/Conduit/commit/147f934bebcb2a818f1a2077b43d6a8e6223a110)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **sync:** add scheduler lifecycle ([841d550](https://github.com/adrighem/Conduit/commit/841d5501ea2d517976ec62fa201934ddd423cba4)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **sync:** bound scheduler admission ([cded7d7](https://github.com/adrighem/Conduit/commit/cded7d7e8e0480472cb697ed0fbcb9e2380e2857)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **sync:** define bounded job contracts ([a5b6742](https://github.com/adrighem/Conduit/commit/a5b6742867e451ec47ce650c1735202d2d1ff663)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **thread:** create WebView on first open ([9e415cf](https://github.com/adrighem/Conduit/commit/9e415cfab5622709f623a24721cce47d1e45d8db)), closes [#10](https://github.com/adrighem/Conduit/issues/10)
* **timeline:** batch incremental frame updates ([b1f136a](https://github.com/adrighem/Conduit/commit/b1f136a06aaf8c3829819d5c59c2b29e6d849b49))
* **timeline:** define revisioned presenter contract ([9a37fad](https://github.com/adrighem/Conduit/commit/9a37fada7bbc5dac55ee52e79dcf25304ee1372a)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **timeline:** increase unread message visibility threshold to 90% ([df56697](https://github.com/adrighem/Conduit/commit/df56697873bdc38ac82ebfd11086949ad74f588f))
* **ui:** open profiles from DM titles ([8f92c5f](https://github.com/adrighem/Conduit/commit/8f92c5fa284fc65c3680c09a27cdcca149e7b500))
* **workspace:** centralize conversation authority ([0bff772](https://github.com/adrighem/Conduit/commit/0bff772fed534bc78147de0c873ef3cf2d034389)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **workspace:** deliver revisioned conversation patches ([0e39acd](https://github.com/adrighem/Conduit/commit/0e39acd8b51fd53928cea66ec5ae0184af56f46a)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **workspace:** persist conversation refresh batches ([e451ce0](https://github.com/adrighem/Conduit/commit/e451ce0d2cfc4ddc73583b375e651e9e95c81999)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **workspace:** persist prefetched history ([2eb1c6d](https://github.com/adrighem/Conduit/commit/2eb1c6d889ed8a69c0af6215d2042fe8258cb225)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **workspace:** unify history and realtime authority ([3c1adf8](https://github.com/adrighem/Conduit/commit/3c1adf8fc17ef40fe5708b028fb3a2257cda3569)), closes [#11](https://github.com/adrighem/Conduit/issues/11)


### Bug Fixes

* **ci:** release view borrow before await ([20fa47f](https://github.com/adrighem/Conduit/commit/20fa47f0bcd0693319b2a5ea15c2e69491695376)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **ci:** satisfy pinned clippy ([84b5474](https://github.com/adrighem/Conduit/commit/84b54744063644e9b7150245c9e3d7253e4ace44)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **ci:** scope pending-write test lock ([1523d6c](https://github.com/adrighem/Conduit/commit/1523d6c53b24fa003d1cffbcf4e986accbc360b3)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **composer:** make formatting controls square ([6ecc627](https://github.com/adrighem/Conduit/commit/6ecc6272a6acc535553bee770b4fe4bb045d20b0))
* **composer:** preserve rich formatting on send ([6921b56](https://github.com/adrighem/Conduit/commit/6921b5633697a63930d5f6118a164da610dfc1e3))
* **composer:** repair build startup and preview layout ([0b7213f](https://github.com/adrighem/Conduit/commit/0b7213f1b5a1031aa45a45040c4482be9631ee01))
* **composer:** use explicit slice iteration ([9094a5f](https://github.com/adrighem/Conduit/commit/9094a5f390cc617287f42c694f33e55ae65c4471))
* **emoji:** render Slack skin-tone modifiers everywhere ([206a712](https://github.com/adrighem/Conduit/commit/206a712b030526bfca3d5b0035ac250b3fd08bdb))
* **emoji:** resolve Slack canonical reaction names ([82c622d](https://github.com/adrighem/Conduit/commit/82c622d2279f96993bb6f68a70665feec937e561))
* **huddles:** bound native media callbacks ([ad2a153](https://github.com/adrighem/Conduit/commit/ad2a153b409e5068f6aa529150e44b80fbd19a61)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **huddles:** harden session teardown ([38bf6c6](https://github.com/adrighem/Conduit/commit/38bf6c6260e3111892531c2ca9564f70d2b8857f)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **messages:** preserve URL preview images ([c3a7eb1](https://github.com/adrighem/Conduit/commit/c3a7eb169e1f8a469ef93a5ab07cbe5c142b9cd3))
* **messages:** render animated Slack GIF shares ([8129099](https://github.com/adrighem/Conduit/commit/8129099f16a05fde767d2c2e4c2a0d1d0788fd90))
* **messages:** render attachment-embedded GIF blocks ([fbe931c](https://github.com/adrighem/Conduit/commit/fbe931cac763a27ab5b4302f52b95d6fe837f79f))
* **runtime:** admit startup follow-up sync jobs ([91303bb](https://github.com/adrighem/Conduit/commit/91303bb8dfb420c0c67f22e3f8def5fc11feb70b)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **runtime:** bound command admission before task creation ([7ecc75c](https://github.com/adrighem/Conduit/commit/7ecc75c4de439591b8a71aa48a2d4b32b439e3e0)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **runtime:** bound huddle actor admission ([321eab8](https://github.com/adrighem/Conduit/commit/321eab853df09e6ee90b15e25f00189bf07322a0)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **runtime:** bound runtime event publication ([7c644ab](https://github.com/adrighem/Conduit/commit/7c644ab2e14f574632d299743258f29d703d6a3d))
* **runtime:** drain realtime work on session shutdown ([65e16fd](https://github.com/adrighem/Conduit/commit/65e16fdb4cf6d84aea97b372ba5c19377a8e35c5)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **runtime:** optimize startup user directory sync ([6590ad0](https://github.com/adrighem/Conduit/commit/6590ad079985dc8ce057b04e6658eb0977767fc2)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **runtime:** schedule startup workspace refresh with Interactive priority ([be3309d](https://github.com/adrighem/Conduit/commit/be3309d6d68580161c6c8e19ab65f30a21fabd46)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **runtime:** use div_ceil for preview bounds ([a99cd59](https://github.com/adrighem/Conduit/commit/a99cd596f73777bdcc8876902009e163f5fbd564)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **security:** remediate cleartext logging in auth and runtime ([23eac34](https://github.com/adrighem/Conduit/commit/23eac34362209e9295377534c673a6694c8606ca))
* **status:** animate custom emoji previews ([a4fcab4](https://github.com/adrighem/Conduit/commit/a4fcab4e8c73b3d88b5d68a1bf2351f7b19e26cc)), closes [#10](https://github.com/adrighem/Conduit/issues/10)
* **status:** render selected custom emoji preview ([51522cd](https://github.com/adrighem/Conduit/commit/51522cdb7b610f36c2f1bea232c087d60f829ebf)), closes [#10](https://github.com/adrighem/Conduit/issues/10)
* **status:** satisfy picker type lint ([46e1f95](https://github.com/adrighem/Conduit/commit/46e1f95d78d40de837193ae584fe7a87aee77156)), closes [#10](https://github.com/adrighem/Conduit/issues/10)
* **store:** harden coordinator batch recovery ([c8b31da](https://github.com/adrighem/Conduit/commit/c8b31daf8f688be655666685ac6eb54b3c3898cd)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **store:** preserve conversation authority ([640658d](https://github.com/adrighem/Conduit/commit/640658dfc7261001ec9a1cc02a51dee29fba2d71)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **store:** satisfy current clippy iterator rules ([0501fef](https://github.com/adrighem/Conduit/commit/0501fef58a70266e47019fe0fb3ef0bf4701143a)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **thread:** satisfy strict lazy renderer lint ([014708a](https://github.com/adrighem/Conduit/commit/014708a0426473e9a0d1ba30e7f34459a969db7c)), closes [#10](https://github.com/adrighem/Conduit/issues/10)
* **timeline:** bound cached preview assets ([a102fca](https://github.com/adrighem/Conduit/commit/a102fcaf63f2d5e6873290c43dbb746eb4a95fc6)), closes [#9](https://github.com/adrighem/Conduit/issues/9)
* **unread:** acknowledge only visible activity ([9d9019b](https://github.com/adrighem/Conduit/commit/9d9019b9c219613d9ba91f7ec5af36b35903db80)), closes [#11](https://github.com/adrighem/Conduit/issues/11)
* **window:** dismiss syncing screen immediately when local cache is loaded ([1e021f4](https://github.com/adrighem/Conduit/commit/1e021f4f8671d621846a74b81129042def94ea0c)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **window:** keep new message picker responsive ([d204494](https://github.com/adrighem/Conduit/commit/d2044943654e0d8fbcef79f50e4a295b2ef3a682))
* **window:** resume cached workspace startup ([706c496](https://github.com/adrighem/Conduit/commit/706c496604e6dc28efc39adbefc1c7ec9b00476a)), closes [#12](https://github.com/adrighem/Conduit/issues/12)


### Performance Improvements

* **runtime:** bound realtime persistence ([fcf641c](https://github.com/adrighem/Conduit/commit/fcf641ce05b9f046a288313d0e68069e6c9024ea)), closes [#12](https://github.com/adrighem/Conduit/issues/12)
* **sidebar:** borrow conversation catalog reads ([130266c](https://github.com/adrighem/Conduit/commit/130266c5681003ed4df353e8de8d610defa82cd9))
* **sidebar:** update changed rows incrementally ([80e672f](https://github.com/adrighem/Conduit/commit/80e672f5840824d29fbb03be909d9ecef7db8107)), closes [#12](https://github.com/adrighem/Conduit/issues/12)

## [0.3.0](https://github.com/adrighem/Conduit/compare/v0.2.0...v0.3.0) (2026-07-29)


### Features

* **composer:** Complete person mentions ([7c88040](https://github.com/adrighem/Conduit/commit/7c88040fe45e5674c48376c951a147b4e3685e96))
* improve unread navigation and sidebar sections ([acca7a0](https://github.com/adrighem/Conduit/commit/acca7a01db6033bbb36a452d601188d69c21c833))
* **messages:** model conversation open sessions ([a9d9af3](https://github.com/adrighem/Conduit/commit/a9d9af3ddf9ff0b25fade46eb28357cfefcaf7a3))
* **messages:** reconcile conversation snapshots ([3e8c95f](https://github.com/adrighem/Conduit/commit/3e8c95f87a0c21d4959eace6762a2a9c55d40e3d))
* **messages:** route opens through immutable intent ([70eb68e](https://github.com/adrighem/Conduit/commit/70eb68e9525bf1357e7e4e1cea8629135a9034d2))
* **messages:** support rich bot messages ([15509ae](https://github.com/adrighem/Conduit/commit/15509aeaedd52bce6450d661bbfb43a9491a2269))
* **messages:** unify initial viewport control ([d96cb25](https://github.com/adrighem/Conduit/commit/d96cb253c5ba37625c307caa9017a6819b14fce1))
* **sidebar:** Add priority conversations section ([161cecd](https://github.com/adrighem/Conduit/commit/161cecdee48a2f447d0ebfda2b42f880a6ea4957))
* **sidebar:** Open DM profiles ([8947521](https://github.com/adrighem/Conduit/commit/89475215a474341e75aa042f97035024b07f9c20))
* **sidebar:** Toggle priority conversations ([8c4b604](https://github.com/adrighem/Conduit/commit/8c4b6043bb3a7afb5ff271d29925ea31532cea7f))
* **slack:** Add conversation star state ([924854d](https://github.com/adrighem/Conduit/commit/924854d356a6f3cdfcb22472d47e891ebd455a22))
* **status:** Add native status editor ([740212a](https://github.com/adrighem/Conduit/commit/740212a19b695322ea58435d29aa590587099c7a))
* **status:** Add Slack status mutation ([0b8e6d9](https://github.com/adrighem/Conduit/commit/0b8e6d949b3804a96e7373f3479cac1aae5d1c21))


### Bug Fixes

* **branding:** Remove obsolete installed icons ([f5654ef](https://github.com/adrighem/Conduit/commit/f5654ef258bc661671122e542cce6a5ea69fd141))
* **ci:** clarify collapsed section branch ([5458004](https://github.com/adrighem/Conduit/commit/54580046e3f5feacb156e955229a3286cb5f3197))
* **ci:** validate main before release automation ([abd93fc](https://github.com/adrighem/Conduit/commit/abd93fc625502de819d29895701d81ea99d0bba6))
* **deps:** remove unused HTTP/3 stack ([280bec6](https://github.com/adrighem/Conduit/commit/280bec60fcf36a40fc3b69ded60cdb1381e04994)), references [#14](https://github.com/adrighem/Conduit/issues/14)
* **messages:** satisfy strict architecture lint ([2628864](https://github.com/adrighem/Conduit/commit/26288645711383c6bb130ba56cb2a7c1f04a5095))
* **sidebar:** Keep priority stars consistent ([16a774b](https://github.com/adrighem/Conduit/commit/16a774bcf45218a630b201309a178e874f0897ee))
* **status:** Fix emoji picker search and load the full catalog ([0b074b2](https://github.com/adrighem/Conduit/commit/0b074b201f9dc9950cc98c4b2daef61828385530))
* **ui:** Fix startup interaction and animate sent messages ([982f628](https://github.com/adrighem/Conduit/commit/982f628582421ef8f87010033e84782c9f066337))
* **ui:** keep message sends responsive ([bbf9539](https://github.com/adrighem/Conduit/commit/bbf9539ca5f0b6d790adcd88d7964b19a1e44d67))

## [0.2.0](https://github.com/adrighem/Conduit/compare/v0.1.2...v0.2.0) (2026-07-23)


### Features

* **attention:** add privacy-safe runtime metrics ([4d6ed69](https://github.com/adrighem/Conduit/commit/4d6ed69d2ba798b8fbfa5263687f38aa2bbe58c9))
* **attention:** define relevance policy ([b3d14b1](https://github.com/adrighem/Conduit/commit/b3d14b1fbbd9e96be8aa1a25f99fe02e801de89e))
* **attention:** integrate canonical notification pipeline ([760fe7c](https://github.com/adrighem/Conduit/commit/760fe7c813e4b6b00c96e82104c0b9c377f29552))
* **preferences:** add live notification filters ([276dbe7](https://github.com/adrighem/Conduit/commit/276dbe73c708824c11dce7c8efdfde3a4b9121d4))


### Bug Fixes

* **runtime:** satisfy strict conversation loader lint ([e88d2f4](https://github.com/adrighem/Conduit/commit/e88d2f4310544a073e65d31c43e8011aaeab79dd))
* **sidebar:** restore unread and recent direct messages ([1da79bd](https://github.com/adrighem/Conduit/commit/1da79bddaad952576c74dafdc3d1e7221aa0c59e))

## [0.1.2](https://github.com/adrighem/Conduit/compare/v0.1.1...v0.1.2) (2026-07-22)


### Bug Fixes

* **ci:** harden release pull request checks ([c590cdb](https://github.com/adrighem/Conduit/commit/c590cdb7c84c3dd277acdda3348a00021b909a6d))
* **ci:** upgrade actions to Node 24 ([02ed3b3](https://github.com/adrighem/Conduit/commit/02ed3b3e305b2728b9fccb042d75a0984e142cbb))

## [0.1.1](https://github.com/adrighem/Conduit/compare/v0.1.0...v0.1.1) (2026-07-21)


### Bug Fixes

* stabilize the first release ([87a537c](https://github.com/adrighem/Conduit/commit/87a537c40cabbabc0ebfcc91d691c6b0325f38de))

## 0.1.0 (2026-07-21)


### Features

* add cached message avatars ([f1639cc](https://github.com/adrighem/Conduit/commit/f1639cc0b46324fc96f557bee527decd70538678))
* add conversation creation and navigation ([2a37d56](https://github.com/adrighem/Conduit/commit/2a37d5695db5dd8f1113acb887d188de46c8232e))
* **auth:** Add XOXC/XOXD login option ([ca8c1f1](https://github.com/adrighem/Conduit/commit/ca8c1f1ec1b8ca3f52cdd98edde8483e72010ac4))
* **auth:** Support XOXC/XOXD token import ([3ff62dc](https://github.com/adrighem/Conduit/commit/3ff62dc9375d56c0ba41ac63bbe03160fa8bd073))
* **history:** Prefetch recent channel history ([6f3750f](https://github.com/adrighem/Conduit/commit/6f3750f239b23657fd1e271b459efa04804a9c32))
* **history:** Reuse cached conversation history ([1c42058](https://github.com/adrighem/Conduit/commit/1c4205878e167d838d1d1c869500eb5360ec77f5))
* **huddles:** add discovery UI and Slack fallback ([9c36309](https://github.com/adrighem/Conduit/commit/9c3630953db2aa83ff381f2ce93f0fbd43bf6cdf))
* **huddles:** add GStreamer media engine ([0d2b199](https://github.com/adrighem/Conduit/commit/0d2b199130ee15bb5b6ca277cec39ce7dace9c19))
* **huddles:** add portal screen sharing ([44e131e](https://github.com/adrighem/Conduit/commit/44e131e019836f4d25dbc8bc51cdfdf54f1212c3))
* **huddles:** add session coordinator ([22707a4](https://github.com/adrighem/Conduit/commit/22707a41922efaa89987627eb76f344e518c02c7))
* **huddles:** complete packaging and validation ([39273c6](https://github.com/adrighem/Conduit/commit/39273c61bc246967f2171faaed920ae684165d16))
* **huddles:** isolate Slack Chime boundary ([0e97e1e](https://github.com/adrighem/Conduit/commit/0e97e1ef4d183af59d7e9fbc8eff73d5a9c9f56b))
* **huddles:** model Slack discovery events ([0df9f74](https://github.com/adrighem/Conduit/commit/0df9f74ce70b039936ee489c9c2f5d43f304e294))
* implement browser-session socket mode and live connection status ([e4b7e62](https://github.com/adrighem/Conduit/commit/e4b7e6270159f737036336e7092daad1bffc337f))
* **lifecycle:** define workspace transitions ([c32f890](https://github.com/adrighem/Conduit/commit/c32f890e24b8d23a92e6ace5c86e51c2385e4598))
* **lifecycle:** emit runtime transitions ([74c1daa](https://github.com/adrighem/Conduit/commit/74c1daa5304aa71840d8fe304d9ee2582664b46f))
* **lifecycle:** render workspace state ([c3703c6](https://github.com/adrighem/Conduit/commit/c3703c6f950af14a62ffced6f32a51668b6f8f2c))
* **links:** accept Slack URIs from the desktop ([6283882](https://github.com/adrighem/Conduit/commit/62838828fd77a25350a1f789f932ce0d9e8e6e7a))
* **links:** parse Slack custom URIs ([0373048](https://github.com/adrighem/Conduit/commit/0373048c8d963b86a421270a99bbb141cdac8641))
* **links:** route Slack URI targets ([3ab71a6](https://github.com/adrighem/Conduit/commit/3ab71a6e5d92a842bddbeeeadd3b8f42f3fa44a1))
* **nav:** Add Ctrl-K conversation switcher ([9588d32](https://github.com/adrighem/Conduit/commit/9588d32d07ce1d2bf35da31bab65b9f0f72254f4))
* **observability:** initialize tracing ([ca201ae](https://github.com/adrighem/Conduit/commit/ca201ae59497fb7bac327f6b4b610417eeaeda3f))
* **observability:** trace runtime work ([9d0f4c5](https://github.com/adrighem/Conduit/commit/9d0f4c5765073c9000bdcaf5daed6978cf8f2969))
* refine conversation navigation and read state ([1346797](https://github.com/adrighem/Conduit/commit/1346797d5e3d85abfc0e909657e4de8ff9bb6277))
* **release:** automate Linux package releases ([d305a9a](https://github.com/adrighem/Conduit/commit/d305a9af635aa9a2923dccda6e25fb56a9d9fdd9))
* **renderer:** Improve semantics and localization ([2794a90](https://github.com/adrighem/Conduit/commit/2794a903dd3c78d603b9fab52c2573704c012175))
* search prospective DMs from GNOME ([2602481](https://github.com/adrighem/Conduit/commit/2602481abd21eb4c52734fdbd70270c3c4ff86b1))
* **services:** add conversation history use case ([5715ae5](https://github.com/adrighem/Conduit/commit/5715ae5d2b8f1ee2516404f419d15f237e3588b6))
* **settings:** persist window and show realtime status ([18aaadb](https://github.com/adrighem/Conduit/commit/18aaadb72e48d06212c9ec721a55f208e1165730))
* show full names in DM navigation ([e406e66](https://github.com/adrighem/Conduit/commit/e406e6649a63c449656496b4a58f66f6be28f9a3))
* **sidebar:** Hide inactive conversations by default ([87b007c](https://github.com/adrighem/Conduit/commit/87b007c905f1bdb832cc1fb1a361868f819d44e0))
* **sidebar:** Load member conversations resiliently ([0daa8e9](https://github.com/adrighem/Conduit/commit/0daa8e952fd6214279a44b0984c484f891bc58a8))
* **store:** add persistent connection hub ([9e4b31a](https://github.com/adrighem/Conduit/commit/9e4b31a096d6118374e32e5a440348308e460be9))
* **store:** add schema v2 cache recovery ([4e306e2](https://github.com/adrighem/Conduit/commit/4e306e23e753edfd75fb5f98aebcb2f725c5471b))
* **store:** batch maintenance transactions ([2b255e6](https://github.com/adrighem/Conduit/commit/2b255e6d82db4a6dc16acbbabb95c8627757af44))
* **sync:** Add optional Socket Mode updates ([95fd6c5](https://github.com/adrighem/Conduit/commit/95fd6c5b8ff2802ffa5e0e88f03096ccd73627ad))
* **ui:** Add adaptive accessible workspace shell ([3076778](https://github.com/adrighem/Conduit/commit/30767782532c8c6f143b42500dbe443330933ec6))
* **ui:** discover and open conversations ([26c919f](https://github.com/adrighem/Conduit/commit/26c919f0907b86e44d8df8696a4e3e6c62f99b30))
* **ui:** localize message timestamps with Intl ([125c847](https://github.com/adrighem/Conduit/commit/125c8477a168831487295660660298f50dccf0f7))
* **ui:** rebuild message quick actions ([25a8a13](https://github.com/adrighem/Conduit/commit/25a8a138f889c35eff50c40ff7e2b4f84adeb660))
* **ux:** Complete conversation workflows ([f02d63b](https://github.com/adrighem/Conduit/commit/f02d63babc5a676dd177b94bca963463cb46a745))
* **workspace:** add canonical coordinator reducer ([5ab1767](https://github.com/adrighem/Conduit/commit/5ab1767f395553f8b4b93621a835c5f7af848701))
* **workspace:** define revisioned pipeline contracts ([918ae95](https://github.com/adrighem/Conduit/commit/918ae95e8cf2f6cd7ae0980a153fdcd0e3333776))
* **workspace:** enforce message merge invariants ([a7e44a2](https://github.com/adrighem/Conduit/commit/a7e44a22b9c531fc92d6b3ad098f176c6a57e00d))


### Bug Fixes

* **auth:** harden browser-session import ([98d41a8](https://github.com/adrighem/Conduit/commit/98d41a879b3f8bb410fca285fd788751c9653686))
* **build:** propagate Meson pkg-config paths ([3d1d196](https://github.com/adrighem/Conduit/commit/3d1d196a6c798c0eaecdc7f0e10a382994a369ee))
* **cache:** Store bounded merged channel history ([c60ae35](https://github.com/adrighem/Conduit/commit/c60ae35a3f258f49bb98e5fbd959cdd4cd57cc64))
* **ci:** Resolve stable Clippy lints ([227b099](https://github.com/adrighem/Conduit/commit/227b0993e8e618e82e72ae8fdf5319f2c0d7fe32))
* **ci:** resolve strict clippy warnings ([9c82a64](https://github.com/adrighem/Conduit/commit/9c82a64a62f15f71d1a10c2437cfd322af9048a2))
* **ci:** stabilize headless keyboard test ([229bd51](https://github.com/adrighem/Conduit/commit/229bd513a630c67c926d3258e1bdb7f2d12779e5))
* clarify initial workspace synchronization ([e3f1d08](https://github.com/adrighem/Conduit/commit/e3f1d082bb9b4a889857586b46b7dcb1e2a264ef))
* **compose:** Send messages on Enter ([c1d130a](https://github.com/adrighem/Conduit/commit/c1d130aaa1aef0f4eef7ecdb21e0f1291a6405eb))
* harden realtime session validation ([890b73a](https://github.com/adrighem/Conduit/commit/890b73a648673b781cd3e5c0c03ec0df6117c236))
* **history:** Refresh latest page after cached render ([033b3f6](https://github.com/adrighem/Conduit/commit/033b3f6a0d8a31c9cdb5aacfb9f53f5799ec8e96))
* **huddles:** satisfy native media lint ([2e3af47](https://github.com/adrighem/Conduit/commit/2e3af47acf8f7d293b1dacffde34492add04bb96))
* keep profile metadata literal ([1e6828c](https://github.com/adrighem/Conduit/commit/1e6828cb6104430673216d25ad2b928961840b31))
* make GNOME search results reliable ([0b83e49](https://github.com/adrighem/Conduit/commit/0b83e491f4b303756c6cd6b1e63bf894ac7fc368))
* **messages:** avoid no-op scroll restoration ([eac85c0](https://github.com/adrighem/Conduit/commit/eac85c0f89424e01fc6794aa1fc844b2ee2abb4e))
* **messages:** Keep timelines anchored at bottom ([cb80c3c](https://github.com/adrighem/Conduit/commit/cb80c3c66ad1c93db07570cadc428a8b3ed10504))
* **messages:** Preserve viewport when loading older history ([66910c5](https://github.com/adrighem/Conduit/commit/66910c5aa06f615e3c3cd0f2f708e841c5285ca3))
* **messages:** Run timeline scroll scripts ([f33252d](https://github.com/adrighem/Conduit/commit/f33252df9e6a9274d1dc39ce6c807712550d9db3))
* **messages:** show full names in author tooltips ([b6ff4e6](https://github.com/adrighem/Conduit/commit/b6ff4e6b2a696f805e33ca2626019160eece335b))
* **messages:** stabilize sent timeline updates ([cdb9d95](https://github.com/adrighem/Conduit/commit/cdb9d95f5986ac77715a4d51a08c2eda15013d33))
* **notifications:** include senders and open threads ([6ec75d8](https://github.com/adrighem/Conduit/commit/6ec75d866e071478fa2ea0ef316485d13487e936))
* **observability:** retain debug activation state ([f1494e5](https://github.com/adrighem/Conduit/commit/f1494e51155704bef1fbb7e9dc2475dcbf594acd))
* **observability:** write traces to stderr ([2e1f281](https://github.com/adrighem/Conduit/commit/2e1f28107a46682c9ca0ce4f0a24ee557282e061))
* **release:** install native media test plugins ([3100301](https://github.com/adrighem/Conduit/commit/310030180b16c18b414e5aa9cc1cf0ac09fde3ef))
* **release:** stabilize native package checks ([d95daa5](https://github.com/adrighem/Conduit/commit/d95daa58b7cdaded676de79f0cdace75dff84af9))
* **release:** use supported Flatpak action inputs ([651ef16](https://github.com/adrighem/Conduit/commit/651ef16269cdb1772a77b0eea0f6a5f8bde46c8c))
* render Slack HTML entities once ([65e4912](https://github.com/adrighem/Conduit/commit/65e491299c088ce77fad6be441eb6b0b2d581696))
* **runtime:** bound startup conversation enrichment ([bf14d09](https://github.com/adrighem/Conduit/commit/bf14d09f0ac1a5622240cde2710e7657b37186db))
* **runtime:** Ignore stale workspace responses ([313b05f](https://github.com/adrighem/Conduit/commit/313b05f6d8a9587c20d9298bebe5b4ca8fa194c3))
* **runtime:** Refresh conversations in background ([7d67cfc](https://github.com/adrighem/Conduit/commit/7d67cfc7f92580cc121a653d5f0b9da0f80e5834))
* **search:** enable D-Bus desktop activation ([82850ea](https://github.com/adrighem/Conduit/commit/82850ea0a4b79bf2dd1d56c6421ae08475a0a245))
* **sidebar:** Avoid user-name refresh churn ([db93e6b](https://github.com/adrighem/Conduit/commit/db93e6b351eeaf5da3fba27566826dbf945ad999))
* **sidebar:** Bold unread conversation titles ([d3f3b99](https://github.com/adrighem/Conduit/commit/d3f3b997eeb8a863a8145f1888ce92a5025d9a84))
* **sidebar:** Cache DM display names ([3570402](https://github.com/adrighem/Conduit/commit/3570402cff090a4b55ff1b4f0197f151fd0eb34c))
* **sidebar:** Keep refresh visually backgrounded ([93eec70](https://github.com/adrighem/Conduit/commit/93eec701015e5a9b153b5344210bc9d3f4f9626b))
* **sidebar:** Preserve populated list during refresh ([6eac9a8](https://github.com/adrighem/Conduit/commit/6eac9a8c62e6854b787952a29c25ff5e2c579a8f))
* stabilize first release packages ([af7ed57](https://github.com/adrighem/Conduit/commit/af7ed578302f37f013c441de5f49ef90adef69d2)), references [#14](https://github.com/adrighem/Conduit/issues/14)
* **store:** avoid whole-cache rewrites for unread updates ([d11f589](https://github.com/adrighem/Conduit/commit/d11f58911663d8447f837a02ec50de61d09f47b6))
* **store:** isolate malformed conversation rows ([2e39530](https://github.com/adrighem/Conduit/commit/2e395306d50a1cb2248022697c905198e864df4e))
* **store:** Serialize cache updates ([5cfb369](https://github.com/adrighem/Conduit/commit/5cfb369d9246721c80f46a3e5f0b7d167106abcd))
* **test:** bound headless window manager teardown ([b8dd38b](https://github.com/adrighem/Conduit/commit/b8dd38b52aae719b253db51b33350bfdc662e99d))
* **timeline:** stabilize resize anchoring ([b48bbde](https://github.com/adrighem/Conduit/commit/b48bbde563ebdba63486d416aa29f75d05c4e13a))
* **ui:** close conversation switcher with Escape ([7b8f1f5](https://github.com/adrighem/Conduit/commit/7b8f1f54ff67ef168e0cc6309ee4ea576ec964a2))
* **ui:** close message overflow after actions ([138e462](https://github.com/adrighem/Conduit/commit/138e462140970b8187200a91c481cb0e0e6c9316))
* **ui:** Recover runtime failures locally ([5c053d0](https://github.com/adrighem/Conduit/commit/5c053d0c65a6dc3bbb49a7071d768714f8503f70))
* **ui:** refine message views and notifications ([b93e743](https://github.com/adrighem/Conduit/commit/b93e7431c698437381361518dabd5267a2d9e2b2))
* **workspace:** box message patch payloads ([3d90764](https://github.com/adrighem/Conduit/commit/3d907643a921d662d1861721b0896fcf03de7639))


### Performance Improvements

* speed up GNOME search provider ([72e567b](https://github.com/adrighem/Conduit/commit/72e567b2ccfd7f179ae2f57e58ae13bd0aa2dfe1))
* **switcher:** open conversation picker immediately ([8367e55](https://github.com/adrighem/Conduit/commit/8367e55545a892a82f81ed64c050699fe669539d))
