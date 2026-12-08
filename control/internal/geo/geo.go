package geo

import (
	"math"
	"strings"
)

// Coord represents a geographic latitude/longitude pair.
type Coord struct {
	Lat float64
	Lon float64
}

var regionCoords = map[string]Coord{
	"us-east-1":      {Lat: 39.0438, Lon: -77.4874},
	"us-east-2":      {Lat: 40.0960, Lon: -82.7850},
	"us-west-1":      {Lat: 37.3541, Lon: -121.9552},
	"us-west-2":      {Lat: 45.8400, Lon: -119.7012},
	"eu-west-1":      {Lat: 53.3498, Lon: -6.2603},
	"eu-central-1":   {Lat: 50.1109, Lon: 8.6821},
	"eu-north-1":     {Lat: 59.3293, Lon: 18.0686},
	"ap-south-1":     {Lat: 19.0760, Lon: 72.8777},
	"ap-southeast-1": {Lat: 1.3521, Lon: 103.8198},
	"ap-northeast-1": {Lat: 35.6762, Lon: 139.6503},
}

var countryCoords = map[string]Coord{
	"US": {Lat: 39.8283, Lon: -98.5795},
	"CA": {Lat: 45.4215, Lon: -75.6972},
	"MX": {Lat: 19.4326, Lon: -99.1332},
	"BR": {Lat: -23.5505, Lon: -46.6333},
	"GB": {Lat: 51.5074, Lon: -0.1278},
	"IE": {Lat: 53.3498, Lon: -6.2603},
	"DE": {Lat: 50.1109, Lon: 8.6821},
	"FR": {Lat: 48.8566, Lon: 2.3522},
	"NL": {Lat: 52.3676, Lon: 4.9041},
	"SE": {Lat: 59.3293, Lon: 18.0686},
	"AE": {Lat: 25.2048, Lon: 55.2708},
	"SA": {Lat: 24.7136, Lon: 46.6753},
	"IN": {Lat: 20.5937, Lon: 78.9629},
	"PK": {Lat: 31.5204, Lon: 74.3587},
	"BD": {Lat: 23.8103, Lon: 90.4125},
	"SG": {Lat: 1.3521, Lon: 103.8198},
	"JP": {Lat: 35.6762, Lon: 139.6503},
	"KR": {Lat: 37.5665, Lon: 126.9780},
	"AU": {Lat: -33.8688, Lon: 151.2093},
	"ZA": {Lat: -26.2041, Lon: 28.0473},
}

// ForRegion returns known coordinates for an AWS region.
func ForRegion(region string) (Coord, bool) {
	c, ok := regionCoords[strings.ToLower(strings.TrimSpace(region))]
	return c, ok
}

// ForCountry returns representative coordinates for an ISO-3166 alpha-2 country code.
func ForCountry(country string) (Coord, bool) {
	c, ok := countryCoords[strings.ToUpper(strings.TrimSpace(country))]
	return c, ok
}

// DistanceKm calculates the great-circle Haversine distance in kilometers.
func DistanceKm(lat1, lon1, lat2, lon2 float64) float64 {
	const earthRadiusKm = 6371.0
	dLat := (lat2 - lat1) * math.Pi / 180.0
	dLon := (lon2 - lon1) * math.Pi / 180.0
	rLat1 := lat1 * math.Pi / 180.0
	rLat2 := lat2 * math.Pi / 180.0

	a := math.Sin(dLat/2)*math.Sin(dLat/2) +
		math.Cos(rLat1)*math.Cos(rLat2)*math.Sin(dLon/2)*math.Sin(dLon/2)
	c := 2 * math.Atan2(math.Sqrt(a), math.Sqrt(1-a))
	return earthRadiusKm * c
}
