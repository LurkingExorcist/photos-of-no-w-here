export interface Post {
  media: Media[];
}

export interface Media {
  uri: string;
  creation_timestamp: number;
  media_metadata?: MediaMetadata;
  title: string;
  cross_post_source: CrossPostSource;
  average_color?: string;
}

export interface CrossPostSource {
  source_app: SourceApp;
}

export type SourceApp = "FB";

export interface MediaMetadata {
  photo_metadata?: PhotoMetadata;
  video_metadata?: VideoMetadata;
}

export interface PhotoMetadata {
  exif_data: PhotoMetadataExifDatum[];
}

export interface PhotoMetadataExifDatum {
  scene_capture_type?: SceneCaptureType;
  software?: Software;
  device_id: DeviceID;
  date_time_digitized?: string;
  date_time_original?: string;
  source_type: string;
}

export type DeviceID = "android-0000000000000000";

export type SceneCaptureType = "standard";

export type Software =
  | "phone"
  | "phone"
  | "MediaTek Camera Application?"
  | "phone"
  | "phone"
  | "phone";

export interface VideoMetadata {
  exif_data: VideoMetadataExifDatum[];
}

export interface VideoMetadataExifDatum {
  device_id: DeviceID;
  date_time_original: string;
  source_type: string;
}
